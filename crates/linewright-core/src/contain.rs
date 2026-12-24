//! `lw contain -- PROGRAM ARGS…`: a wrapper that runs a program so that
//! nothing the program starts outlives it. Once
//! the program exits, or `serve` closes the control socket, it ends every
//! process under it, those that left the program's process group and
//! session included.
//!
//! It relays the program's standard output and error to its own, and closes
//! its own once the program and every process under it have ended, with
//! every byte they wrote relayed. A process beyond its reach that still holds
//! the program's streams then holds the wrapper's output no longer.
//!
//! It sets [`MARK_VARIABLE`] in the program's environment to a value no
//! other wrapper gives it. Under the wrapper is every process that descends
//! by parent from it, or from a process started with that mark in its
//! environment, whose parent may since have exited.
//!
//! On Linux it is a child subreaper (`PR_SET_CHILD_SUBREAPER` in
//! <https://man7.org/linux/man-pages/man2/PR_SET_CHILD_SUBREAPER.2const.html>),
//! so a process whose parent exits is re-parented to it rather than to PID 1,
//! and stays within its reach whatever its environment. Elsewhere a process
//! started with an environment cleared of the mark is beyond its reach once
//! its parent has exited.

use std::ffi::{OsStr, OsString};
use std::io::{PipeReader, PipeWriter, Read as _, Write};
use std::os::fd::AsFd;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitOptions, WaitStatus};

/// The variable that tells the wrapper where `serve` listens for it.
pub const CONTROL_VARIABLE: &str = "LINEWRIGHT_CONTAIN_CONTROL";

/// The variable the wrapper sets in its program's environment, to a value
/// unique to the wrapper, replacing any value it was given.
pub const MARK_VARIABLE: &str = "LINEWRIGHT_CONTAIN_MARK";

/// How long the processes left have to end on SIGTERM before they are sent
/// SIGKILL.
const GRACE: Duration = Duration::from_secs(2);

/// The variable macOS's CoreFoundation adds to the environment of the
/// process it loads into when it is missing.
pub const CF_TEXT_ENCODING: &str = "__CF_USER_TEXT_ENCODING";

/// What the wrapper exits with when it cannot run the program, as `env`
/// does when it fails itself.
const CANNOT_CONTAIN: u8 = 125;

/// What `serve` tells the wrapper on the control socket once it has checked
/// that the wrapper is its peer, and before the wrapper starts the program.
/// The wrapper waits for it. `serve` sends nothing after it: the socket's end, however
/// `serve` closes it or ends, is the word to end.
pub const GO_AHEAD: &str = "go\n";

/// What the wrapper tells `serve` on the control socket, in one line, once
/// it has had the [`GO_AHEAD`] and tried to start the program.
#[derive(Debug, PartialEq, Eq)]
pub enum Report {
    Started,
    /// With the OS's error number, if it gave one.
    Failed(Option<i32>),
}

impl Report {
    pub fn line(&self) -> String {
        match self {
            Report::Started => "started\n".into(),
            Report::Failed(Some(errno)) => format!("failed {errno}\n"),
            Report::Failed(None) => "failed\n".into(),
        }
    }

    pub fn parse(line: &str) -> Option<Report> {
        match line.trim_end() {
            "started" => Some(Report::Started),
            "failed" => Some(Report::Failed(None)),
            line => match line.split_once(' ')? {
                ("failed", errno) => Some(Report::Failed(Some(errno.parse().ok()?))),
                _ => None,
            },
        }
    }
}

/// Runs `program` with `args`, which inherit the wrapper's standard input,
/// working directory and the environment it was given, and reports on the
/// control socket whether it started. Relays the program's standard output
/// and error to the wrapper's own. Returns, once every process under the
/// wrapper has ended and every byte the program's output and error held then
/// has been relayed, as the program did: with its exit code, or by the
/// signal that ended it. The wrapper's standard output and error then close,
/// even while a process beyond its reach holds the program's.
pub fn main(program: &OsStr, args: &[OsString]) -> ExitCode {
    let Some(path) = std::env::var_os(CONTROL_VARIABLE) else {
        eprintln!("{}: `contain` is for Linewright's own use", crate::COMMAND);
        return ExitCode::from(CANNOT_CONTAIN);
    };
    let mut control = match reach_serve(&path) {
        Ok(control) => control,
        Err(e) => {
            eprintln!("{}: reaching serve: {e}", crate::COMMAND);
            return ExitCode::from(CANNOT_CONTAIN);
        }
    };
    let wrapper = Arc::new(Wrapper::new());
    let started = become_subreaper(wrapper.me)
        .map_err(std::io::Error::from)
        .and_then(|()| {
            let stop = Stop::new()?;
            let mut command = Command::new(program);
            command
                .args(args)
                .env_remove(CONTROL_VARIABLE)
                .env(MARK_VARIABLE, &wrapper.mark.value);
            let outlets = Outlets::set(&mut command)?;
            if cfg!(target_os = "macos") {
                command.env_remove(CF_TEXT_ENCODING);
            }
            Ok((command.spawn()?, outlets, stop))
        });
    let report = match &started {
        Ok(_) => Report::Started,
        Err(e) => Report::Failed(e.raw_os_error()),
    };
    let _ = control.write_all(report.line().as_bytes());
    let Ok((mut child, outlets, stop)) = started else {
        return ExitCode::from(CANNOT_CONTAIN);
    };
    let pid = Pid::from_child(&child);
    let relay = Relay::start(outlets.streams(&mut child), stop);
    let ending = Arc::clone(&wrapper);
    std::thread::spawn(move || {
        let _ = control.read_to_end(&mut Vec::new());
        ending.end_all(Reaping::No);
    });
    let status = wait_for(pid);
    wrapper.end_all(Reaping::Yes);
    relay.finish();
    match status {
        Ok(status) => exit_as(status),
        Err(e) => {
            eprintln!("{}: waiting for the program: {e}", crate::COMMAND);
            ExitCode::FAILURE
        }
    }
}

/// The control socket at `path`, once `serve` has given the [`GO_AHEAD`].
fn reach_serve(path: &OsStr) -> std::io::Result<UnixStream> {
    let mut control = UnixStream::connect(path)?;
    let mut word = [0; GO_AHEAD.len()];
    control.read_exact(&mut word)?;
    if word != GO_AHEAD.as_bytes() {
        return Err(std::io::Error::other(format!(
            "expected the go-ahead, got {:?}",
            String::from_utf8_lossy(&word)
        )));
    }
    Ok(control)
}

#[cfg(target_os = "linux")]
fn become_subreaper(me: Pid) -> rustix::io::Result<()> {
    rustix::process::set_child_subreaper(Some(me))
}

#[cfg(not(target_os = "linux"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the same signature as Linux's, which can fail"
)]
fn become_subreaper(_: Pid) -> rustix::io::Result<()> {
    Ok(())
}

/// The program's status, reaping meanwhile the processes re-parented to the
/// wrapper as they end.
#[cfg(target_os = "linux")]
fn wait_for(program: Pid) -> rustix::io::Result<WaitStatus> {
    loop {
        if let Some((pid, status)) = rustix::process::wait(WaitOptions::empty())?
            && pid == program
        {
            return Ok(status);
        }
    }
}

/// The program's status.
#[cfg(not(target_os = "linux"))]
fn wait_for(program: Pid) -> rustix::io::Result<WaitStatus> {
    loop {
        if let Some((_, status)) = rustix::process::waitpid(Some(program), WaitOptions::empty())? {
            return Ok(status);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reaping {
    /// Reaps the processes re-parented to the wrapper, and returns only
    /// once it has no child left.
    Yes,
    /// Leaves them unreaped, and returns once every process under the
    /// wrapper has ended or been sent SIGKILL.
    No,
}

/// The wrapper itself: its process and the mark it gives its program.
struct Wrapper {
    me: Pid,
    mark: Mark,
    /// Held while ending the processes under the wrapper, so that one
    /// ending never counts another's listing of the processes among them.
    ending: Mutex<()>,
}

impl Wrapper {
    fn new() -> Wrapper {
        Wrapper {
            me: rustix::process::getpid(),
            mark: Mark::new(),
            ending: Mutex::new(()),
        }
    }

    /// Sends every process under the wrapper SIGTERM, and SIGKILL to those
    /// left after [`GRACE`], again and again, so that one started meanwhile
    /// ends too. Returns once no other call of it is ending them.
    #[expect(
        clippy::disallowed_methods,
        reason = "the grace other processes are given to end, which only real time gives"
    )]
    fn end_all(&self, reaping: Reaping) {
        let _ending = self.ending.lock().unwrap_or_else(PoisonError::into_inner);
        signal_all(&self.under(), Signal::TERM);
        let deadline = Instant::now() + GRACE;
        loop {
            let children_left = reaping == Reaping::Yes && reap();
            let left = self.under();
            if left.is_empty() && !children_left {
                return;
            }
            if Instant::now() >= deadline {
                signal_all(&left, Signal::KILL);
                if reaping == Reaping::No {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The running processes under the wrapper.
    fn under(&self) -> Vec<Pid> {
        under(&running(&self.mark), self.me)
    }
}

fn signal_all(processes: &[Pid], signal: Signal) {
    for &pid in processes {
        let _ = rustix::process::kill_process(pid, signal);
    }
}

/// Reaps the wrapper's children that have ended. Whether it has a child
/// left.
#[cfg(target_os = "linux")]
fn reap() -> bool {
    loop {
        match rustix::process::wait(WaitOptions::NOHANG) {
            Ok(Some(_)) => {}
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

/// Whether the wrapper has a child left, which off Linux it never has once
/// [`wait_for`] has returned.
#[cfg(not(target_os = "linux"))]
fn reap() -> bool {
    false
}

/// The program's status, as the wrapper's own.
fn exit_as(status: WaitStatus) -> ExitCode {
    if let Some(code) = status.exit_status() {
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    let signal = status.terminating_signal().unwrap_or(0);
    if let Some(raised) = Signal::from_named_raw(signal) {
        let _ = rustix::process::kill_process(rustix::process::getpid(), raised);
    }
    // Rust ignores SIGPIPE (https://github.com/rust-lang/rust/issues/62569),
    // so raising it leaves the wrapper running; it then exits as a shell
    // reports a signal (https://www.gnu.org/software/bash/manual/html_node/Exit-Status.html).
    ExitCode::from(128_u8.saturating_add(u8::try_from(signal).unwrap_or(0)))
}

/// The value a wrapper sets [`MARK_VARIABLE`] to: a version 4 UUID, which
/// no other wrapper's is
/// (<https://www.rfc-editor.org/rfc/rfc9562#name-uuid-version-4>).
struct Mark {
    value: String,
}

impl Mark {
    fn new() -> Mark {
        Mark {
            value: uuid::Uuid::new_v4().to_string(),
        }
    }

    /// The entry the mark makes in an environment.
    #[cfg(not(target_os = "linux"))]
    fn entry(&self) -> String {
        format!("{MARK_VARIABLE}={}", self.value)
    }
}

/// A running process: its ID, its parent's, and whether it was started
/// with the wrapper's mark in its environment.
struct Process {
    pid: Pid,
    parent: Option<Pid>,
    marked: bool,
}

/// Of `processes`, every one under the wrapper `me`: the marked ones, and
/// those that descend by parent from `me` or from a marked one. `me`
/// itself is left out.
fn under(processes: &[Process], me: Pid) -> Vec<Pid> {
    let mut found = vec![me];
    found.extend(
        processes
            .iter()
            .filter(|process| process.marked && process.pid != me)
            .map(|process| process.pid),
    );
    let mut at = 0;
    while at < found.len() {
        let parent = found[at];
        for process in processes {
            if process.parent == Some(parent) && !found.contains(&process.pid) {
                found.push(process.pid);
            }
        }
        at += 1;
    }
    found.remove(0);
    found
}

/// The running processes, from `/proc`, none of them marked. Ended ones
/// not yet reaped are left out.
#[cfg(target_os = "linux")]
fn running(_: &Mark) -> Vec<Process> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let pid = Pid::from_raw(entry.ok()?.file_name().to_str()?.parse().ok()?)?;
            from_stat(
                pid,
                &std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?,
            )
        })
        .collect()
}

/// The process `pid`, from its `/proc/PID/stat`, unless it has ended:
/// <https://man7.org/linux/man-pages/man5/proc_pid_stat.5.html>.
#[cfg(target_os = "linux")]
fn from_stat(pid: Pid, stat: &str) -> Option<Process> {
    // The name, in parentheses, can hold a `)`:
    // https://man7.org/linux/man-pages/man5/proc_pid_stat.5.html
    let mut fields = stat[stat.rfind(')')? + 1..].split_whitespace();
    let state = fields.next()?;
    let parent = Pid::from_raw(fields.next()?.parse().ok()?);
    (state != "Z" && state != "X").then_some(Process {
        pid,
        parent,
        marked: false,
    })
}

/// The running processes, from `ps`, leaving out the `ps` itself, each
/// marked if its environment as at exec holds `mark`'s entry. Ended ones
/// not yet reaped are left out.
#[cfg(not(target_os = "linux"))]
fn running(mark: &Mark) -> Vec<Process> {
    let Ok(ps) = Command::new("ps")
        .args(["-A", "-E", "-ww", "-o", "pid=,ppid=,stat=,command="])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return Vec::new();
    };
    let ps_pid = Pid::from_child(&ps);
    let Ok(output) = ps.wait_with_output() else {
        return Vec::new();
    };
    let entry = mark.entry();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| from_ps_line(line, &entry))
        .filter(|process| process.pid != ps_pid)
        .collect()
}

/// The process on a line of `ps -E -o pid=,ppid=,stat=,command=`, unless
/// it has ended, marked if a word of its command holds `entry` whole.
/// `-E` follows the command's arguments with the environment as at exec,
/// each joined by a space, so an argument can pass for an entry:
/// <https://keith.github.io/xcode-man-pages/ps.1.html>.
#[cfg(not(target_os = "linux"))]
fn from_ps_line(line: &str, entry: &str) -> Option<Process> {
    let mut fields = line.split_whitespace();
    let pid = Pid::from_raw(fields.next()?.parse().ok()?)?;
    let parent = Pid::from_raw(fields.next()?.parse().ok()?);
    let state = fields.next()?;
    let marked = fields.any(|word| word == entry);
    (!state.starts_with('Z')).then_some(Process {
        pid,
        parent,
        marked,
    })
}

/// Where the program's standard output and error go: to pipes of their
/// own, or, when the wrapper's own output and error are the same file, as
/// a shell's `2>&1` makes them, to one pipe, so that they keep their order.
enum Outlets {
    Apart,
    Together(PipeReader),
}

impl Outlets {
    /// Sets `command`'s standard output and error.
    fn set(command: &mut Command) -> std::io::Result<Outlets> {
        if same_file(std::io::stdout(), std::io::stderr()) {
            let (reader, writer) = std::io::pipe()?;
            command.stdout(writer.try_clone()?).stderr(writer);
            Ok(Outlets::Together(reader))
        } else {
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            Ok(Outlets::Apart)
        }
    }

    /// The streams of `child`, spawned with these outlets, each with the
    /// wrapper's own it is relayed to.
    fn streams(self, child: &mut Child) -> Vec<Stream> {
        match self {
            Outlets::Apart => [
                child
                    .stdout
                    .take()
                    .map(|from| Stream::new(from.into(), std::io::stdout())),
                child
                    .stderr
                    .take()
                    .map(|from| Stream::new(from.into(), std::io::stderr())),
            ]
            .into_iter()
            .flatten()
            .collect(),
            Outlets::Together(reader) => vec![Stream::new(reader.into(), std::io::stdout())],
        }
    }
}

/// Whether `a` and `b` are open on the same file.
fn same_file(a: impl AsFd, b: impl AsFd) -> bool {
    match (rustix::fs::fstat(a), rustix::fs::fstat(b)) {
        (Ok(a), Ok(b)) => (a.st_dev, a.st_ino) == (b.st_dev, b.st_ino),
        _ => false,
    }
}

/// A pipe whose writing end, once closed, tells the relay to stop.
struct Stop {
    heard: PipeReader,
    told: PipeWriter,
}

impl Stop {
    fn new() -> std::io::Result<Stop> {
        let (heard, told) = std::io::pipe()?;
        Ok(Stop { heard, told })
    }
}

/// The relaying of the program's standard output and error to the
/// wrapper's own, each by a thread of its own.
struct Relay {
    told: PipeWriter,
    threads: Vec<JoinHandle<()>>,
}

impl Relay {
    /// Relays each of `streams` as it carries bytes, until
    /// [`Relay::finish`].
    fn start(streams: Vec<Stream>, Stop { heard, told }: Stop) -> Relay {
        let threads = streams
            .into_iter()
            .filter_map(|stream| {
                let heard = heard.try_clone().ok()?;
                Some(std::thread::spawn(move || stream.relay(&heard)))
            })
            .collect();
        Relay { told, threads }
    }

    /// Relays the bytes the program's streams hold now, which are every
    /// byte their writers that have ended wrote, and returns once it has
    /// closed them. A caller of the wrapper that holds its output or error
    /// unread, once that pipe is full, holds this back.
    fn finish(self) {
        drop(self.told);
        for thread in self.threads {
            let _ = thread.join();
        }
    }
}

/// One of the program's streams, and the wrapper's own it is relayed to.
/// Once writing to the wrapper's own fails, the program's stream closes, as
/// a pipe with no reader would.
struct Stream {
    from: OwnedFd,
    to: Box<dyn Write + Send>,
}

impl Stream {
    fn new(from: OwnedFd, to: impl Write + Send + 'static) -> Stream {
        Stream {
            from,
            to: Box::new(to),
        }
    }

    /// Relays what `from` carries until it ends, or `heard` is readable or
    /// at its end, and then relays the bytes `from` holds then.
    fn relay(mut self, heard: &PipeReader) {
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let mut fds = [
                PollFd::new(&self.from, PollFlags::IN),
                PollFd::new(heard, PollFlags::IN),
            ];
            match rustix::event::poll(&mut fds, None) {
                Ok(_) => {}
                Err(Errno::INTR) => continue,
                Err(_) => break,
            }
            let [carries, stopped] = fds.map(|fd| !fd.revents().is_empty());
            if stopped {
                break;
            }
            if carries && self.relay_once(&mut buffer).is_none() {
                return;
            }
        }
        self.drain(&mut buffer);
    }

    /// Relays the bytes `from` holds now, and no more.
    fn drain(&mut self, buffer: &mut [u8]) {
        let mut left = rustix::io::ioctl_fionread(&self.from).unwrap_or(0);
        while left > 0 {
            let want = usize::try_from(left).map_or(buffer.len(), |left| left.min(buffer.len()));
            let Some(read) = self.relay_once(&mut buffer[..want]) else {
                return;
            };
            left = left.saturating_sub(u64::try_from(read).unwrap_or(u64::MAX));
        }
    }

    /// Relays what one read of `from` into `buffer` gives, and how many
    /// bytes that was. `None` once `from` has ended, reading it has failed
    /// or writing to `to` has.
    fn relay_once(&mut self, buffer: &mut [u8]) -> Option<usize> {
        let read = loop {
            match rustix::io::read(&self.from, &mut *buffer) {
                Ok(0) => return None,
                Ok(read) => break read,
                Err(Errno::INTR) => {}
                Err(_) => return None,
            }
        };
        let bytes = &buffer[..read];
        self.to
            .write_all(bytes)
            .and_then(|()| self.to.flush())
            .ok()
            .map(|()| read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pid(raw: i32) -> Pid {
        Pid::from_raw(raw).unwrap()
    }

    fn process(raw: i32, parent: i32, marked: bool) -> Process {
        Process {
            pid: pid(raw),
            parent: Pid::from_raw(parent),
            marked,
        }
    }

    fn sorted(pids: Vec<Pid>) -> Vec<i32> {
        let mut raw: Vec<i32> = pids
            .into_iter()
            .map(Pid::as_raw_nonzero)
            .map(i32::from)
            .collect();
        raw.sort_unstable();
        raw
    }

    #[test_log::test]
    fn under_the_wrapper_is_what_descends_from_it_by_parent() {
        let table = [
            process(1, 0, false),
            process(10, 1, false),
            process(11, 10, false),
            process(12, 11, false),
            process(13, 11, false),
            process(20, 1, false),
        ];

        assert_eq!(sorted(under(&table, pid(10))), [11, 12, 13]);
    }

    #[test_log::test]
    fn an_orphan_that_carries_the_mark_is_under_the_wrapper_with_what_descends_from_it() {
        let table = [
            process(1, 0, false),
            process(10, 1, false),
            process(11, 10, true),
            process(30, 1, true),
            process(31, 30, false),
            process(32, 31, false),
            process(40, 1, false),
        ];

        assert_eq!(sorted(under(&table, pid(10))), [11, 30, 31, 32]);
    }

    #[test_log::test]
    fn a_process_started_without_the_mark_is_under_the_wrapper_only_while_its_parent_is() {
        let table = [
            process(1, 0, false),
            process(10, 1, false),
            process(11, 10, true),
            process(12, 11, false),
            process(13, 1, false),
        ];

        assert_eq!(sorted(under(&table, pid(10))), [11, 12]);
    }

    #[test_log::test]
    fn a_marked_process_is_counted_once_however_it_is_reached() {
        let table = [
            process(10, 1, false),
            process(11, 10, true),
            process(12, 11, true),
        ];

        assert_eq!(under(&table, pid(10)), [pid(11), pid(12)]);
    }

    #[test_log::test]
    fn the_wrapper_is_never_under_itself_even_when_marked() {
        let table = [process(10, 1, true), process(11, 10, false)];

        assert_eq!(under(&table, pid(10)), [pid(11)]);
    }
}
