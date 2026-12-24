//! A stand-in for Claude Code's `claude`: it carries out the [`Scenario`] in
//! `<path>.json`, where `<path>` is the path it was invoked by.

pub use linewright_core::testing::scenario;

use std::ffi::{OsStr, OsString};
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context as _, bail};
use scenario::{LoggedTurn, STAGE_VARIABLE, Scenario, Step};

use linewright_core::domain::Timestamp;

/// The first argument the fake starts itself again with, to stand in for a
/// process left in a session of its own; the second names the file it
/// writes its PID to once it is in that session.
pub(crate) const OWN_SESSION: &str = "--fake-claude-own-session";

/// The first argument the fake starts itself again with, to stand in for a
/// process left behind that only sleeps.
const SLEEP: &str = "--fake-claude-sleep";

/// The flag that has Claude Code fork the session it resumes into a new
/// one: <https://code.claude.com/docs/en/cli-reference>.
const FORK_SESSION: &str = "--fork-session";

/// How long a process the fake leaves, or the fake hanging, sleeps.
const LEFT_FOR: Duration = Duration::from_secs(300);

/// How often the fake looks for the PID file of the process it leaves in a
/// session of its own.
const POLL: Duration = Duration::from_millis(10);

#[expect(
    clippy::disallowed_methods,
    reason = "a fake program, which keeps the real time of what it stands for"
)]
pub fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os();
    let invoked = args.next().context("no argv[0]")?;
    let args: Vec<OsString> = args.collect();
    match args.first().and_then(|arg| arg.to_str()) {
        Some(OWN_SESSION) => {
            let pid = args.get(1).context("no PID file")?;
            return in_own_session(Path::new(pid));
        }
        Some(SLEEP) => {
            std::thread::sleep(LEFT_FOR);
            return Ok(());
        }
        _ => {}
    }
    let mut scenario: Scenario = beside(&invoked)?;
    let mut prompt = String::new();
    let steps = if args.first().is_some_and(|arg| arg == "--version") {
        scenario.version
    } else {
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut prompt)?;
        let forked = scenario
            .forked
            .filter(|_| args.iter().any(|arg| arg == FORK_SESSION));
        let staged = std::env::var(STAGE_VARIABLE)
            .ok()
            .and_then(|stage| scenario.stages.remove(&stage));
        forked.or(staged).unwrap_or(scenario.turn)
    };
    let turn = Invoked {
        args: &args,
        prompt: &prompt,
    };
    for step in steps {
        if let Some(status) = carry_out(step, &turn, scenario.stamped_ahead_millis)? {
            std::process::exit(status);
        }
    }
    Ok(())
}

/// The path a fake was invoked by: `invoked` itself when it holds a `/`,
/// and otherwise the first file of that name on `PATH`.
pub(crate) fn invoked_path(invoked: &OsStr) -> anyhow::Result<PathBuf> {
    if invoked.as_bytes().contains(&b'/') {
        return Ok(PathBuf::from(invoked));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(invoked))
        .find(|candidate| candidate.is_file())
        .with_context(|| format!("no {} on PATH", invoked.display()))
}

/// The path a fake was invoked by, as [`invoked_path`] finds it, with
/// `suffix` added.
pub(crate) fn suffixed(invoked: &OsStr, suffix: &str) -> anyhow::Result<PathBuf> {
    let mut path = invoked_path(invoked)?.into_os_string();
    path.push(suffix);
    Ok(PathBuf::from(path))
}

/// The scenario beside the path a fake was invoked by, as [`invoked_path`]
/// finds it, in `<path>.json`.
pub(crate) fn beside<T: serde::de::DeserializeOwned>(invoked: &OsStr) -> anyhow::Result<T> {
    let json = suffixed(invoked, ".json")?;
    let text = std::fs::read_to_string(&json)
        .with_context(|| format!("reading the scenario {}", json.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing the scenario {}", json.display()))
}

/// What a fake was given on a turn: its arguments and its prompt.
pub(crate) struct Invoked<'a> {
    pub args: &'a [OsString],
    pub prompt: &'a str,
}

impl Invoked<'_> {
    /// The argument after the last `flag`, if any.
    pub(crate) fn after(&self, flag: &str) -> Option<&OsString> {
        self.args
            .windows(2)
            .filter(|pair| pair[0] == flag)
            .map(|pair| &pair[1])
            .next_back()
    }
}

/// Carries out `step`, the fake having been given `invoked`, returning the
/// status to exit with if the step ends the fake. Streamed events are
/// stamped as [`Scenario::stamped_ahead_millis`], `stamped_ahead_millis`,
/// says.
#[expect(
    clippy::disallowed_methods,
    reason = "a fake program, which keeps the real time of what it stands for"
)]
fn carry_out(
    step: Step,
    invoked: &Invoked,
    stamped_ahead_millis: Option<i64>,
) -> anyhow::Result<Option<i32>> {
    match step {
        Step::Say(line) => say(&line)?,
        Step::Stream(events) => {
            for mut event in events {
                if let Some(ahead) = stamped_ahead_millis
                    && event.get("timestamp").is_none()
                {
                    let now = std::time::SystemTime::now();
                    let by = Duration::from_millis(ahead.unsigned_abs());
                    let at = if ahead < 0 { now - by } else { now + by };
                    let ts = chrono::DateTime::<chrono::Utc>::from(at)
                        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                    event["timestamp"] = serde_json::Value::String(ts);
                }
                say(&event.to_string())?;
            }
        }
        Step::Stderr(text) => {
            let mut stderr = std::io::stderr();
            stderr.write_all(text.as_bytes())?;
            stderr.flush()?;
        }
        Step::Log { dir } => log(&dir, invoked)?,
        Step::Keep { projects, entry } => {
            let session = invoked
                .after("--session-id")
                .or_else(|| invoked.after("--resume"))
                .context("no --session-id or --resume")?;
            std::fs::create_dir_all(&projects)?;
            let mut name = session.clone();
            name.push(".jsonl");
            let transcript = projects.join(name);
            if invoked.args.iter().any(|arg| arg == FORK_SESSION) && !transcript.exists() {
                let record = invoked.after("--resume").context("no --resume")?;
                std::fs::copy(record, &transcript).context("copying the forked record")?;
            }
            append(&transcript, format!("{entry}\n").as_bytes())?;
        }
        Step::WaitFor(gate) => linewright_core::testing::wait_at_turnstile(&gate)
            .with_context(|| format!("waiting at the turnstile {}", gate.display()))?,
        Step::Ring(path) => append(&path, b"\n")?,
        Step::WriteProcessGroup(path) => {
            let group = rustix::process::getpgrp().as_raw_nonzero();
            std::fs::write(&path, format!("{group}\n"))?;
        }
        Step::WriteProcessId(path) => std::fs::write(&path, format!("{}\n", std::process::id()))?,
        Step::LeaveInOwnSession { pid } => leave_in_own_session(&pid)?,
        Step::LeaveHoldingOutput => {
            Command::new(std::env::current_exe()?)
                .arg(SLEEP)
                .stdin(Stdio::null())
                .spawn()?;
        }
        Step::Sleep(millis) => std::thread::sleep(Duration::from_millis(millis)),
        Step::WaitForUsageLimit {
            resets_at,
            lifts,
            retry_every_millis,
        } => wait_for_usage_limit(
            resets_at,
            &lifts,
            Duration::from_millis(retry_every_millis),
            stamped_ahead_millis,
        )?,
        Step::Commit {
            path,
            contents,
            message,
        } => commit(&path, &contents, &message)?,
        Step::Answer { result } => {
            let text = result.to_string();
            say(&serde_json::json!({
                "type": "assistant",
                "message": {
                    "id": "msg_fake_answer",
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "text", "text": text}],
                },
                "parent_tool_use_id": null,
            })
            .to_string())?;
            say(&serde_json::json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": text,
            })
            .to_string())?;
        }
        Step::Hang => std::thread::sleep(LEFT_FOR),
        Step::Hold => loop {
            std::thread::park();
        },
        Step::Exit(status) => return Ok(Some(status)),
    }
    Ok(None)
}

/// Waits for the usage limit as [`Step::WaitForUsageLimit`] says, counting
/// down to the reset on the clock `stamped_ahead_millis` names, as
/// [`Scenario::stamped_ahead_millis`] says.
#[expect(
    clippy::disallowed_methods,
    reason = "a fake program, which keeps the real time of what it stands for"
)]
fn wait_for_usage_limit(
    resets_at: Option<Timestamp>,
    lifts: &Path,
    retry_every: Duration,
    stamped_ahead_millis: Option<i64>,
) -> anyhow::Result<()> {
    let lifts = lifts.to_path_buf();
    let (lift, lifted) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = lift.send(linewright_core::testing::wait_at_turnstile(&lifts));
    });
    say(&serde_json::json!({
        "type": "rate_limit_event",
        "rate_limit_info": {
            "status": "rejected",
            "resetsAt": resets_at.map(|at| at.timestamp()),
            "rateLimitType": "five_hour",
        },
    })
    .to_string())?;
    for attempt in 1.. {
        say(r#"{"type":"keep_alive"}"#)?;
        let now =
            chrono::Utc::now() + chrono::TimeDelta::milliseconds(stamped_ahead_millis.unwrap_or(0));
        let delay = resets_at.map_or(retry_every, |at| (at - now).to_std().unwrap_or_default());
        say(&serde_json::json!({
            "type": "system",
            "subtype": "api_retry",
            "attempt": attempt,
            "retry_delay_ms": u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
            "error_status": 429,
            "error": "rate_limit",
        })
        .to_string())?;
        match lifted.recv_timeout(retry_every) {
            Ok(waited) => return waited.context("waiting for the usage limit to lift"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                bail!("the wait for the usage limit to lift ended")
            }
        }
    }
    Ok(())
}

/// Writes `contents` to `path` and commits it, as [`Step::Commit`] says.
pub(crate) fn commit(path: &Path, contents: &str, message: &str) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, contents)?;
    git(&[OsStr::new("add"), OsStr::new("--"), path.as_os_str()])?;
    git(&[
        OsStr::new("-c"),
        OsStr::new("user.name=fake-claude"),
        OsStr::new("-c"),
        OsStr::new("user.email=fake-claude@example.com"),
        OsStr::new("commit"),
        OsStr::new("--quiet"),
        OsStr::new("--message"),
        OsStr::new(message),
    ])
}

fn git(args: &[&OsStr]) -> anyhow::Result<()> {
    let status = Command::new("git").args(args).status()?;
    if !status.success() {
        anyhow::bail!("git {args:?}: {status}");
    }
    Ok(())
}

/// Writes `line` to standard output and flushes it.
pub(crate) fn say(line: &str) -> std::io::Result<()> {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{line}")?;
    stdout.flush()
}

/// Logs what the fake was given, as [`Step::Log`] says.
pub(crate) fn log(dir: &Path, invoked: &Invoked) -> anyhow::Result<()> {
    let var = |name| std::env::var_os(name).unwrap_or_default();
    let mut logged = Vec::new();
    for arg in invoked.args {
        let arg = scenario::logged_arg(&arg.to_string_lossy());
        logged.extend_from_slice(&line(&[arg.as_bytes()]));
    }
    logged.push(b'\n');
    append(&dir.join("args.log"), &logged)?;
    append(
        &dir.join("tmpdir.log"),
        &line(&[b"TMPDIR=", var("TMPDIR").as_bytes()]),
    )?;
    append(
        &dir.join("shell.log"),
        &line(&[var("CLAUDE_CODE_SHELL").as_bytes()]),
    )?;
    // On macOS, CoreFoundation, which the fake links, sets this variable in
    // the fake's own process before `main`, and `lw contain` never passes it
    // there:
    // https://github.com/apple-oss-distributions/CF/blob/dc54c6bb1c1e5e0b9486c1d26dd5bef110b20bf3/CFStringEncodings.c#L940
    let env: Vec<u8> = std::env::vars_os()
        .filter(|(name, _)| {
            !(cfg!(target_os = "macos") && name == linewright_core::contain::CF_TEXT_ENCODING)
        })
        .flat_map(|(name, value)| line(&[name.as_bytes(), b"=", value.as_bytes()]))
        .collect();
    std::fs::write(dir.join("env.log"), env)?;
    let turn = LoggedTurn {
        dir: std::env::current_dir()?,
        prompt: invoked.prompt.to_string(),
    };
    append(
        &dir.join("turns.jsonl"),
        &line(&[serde_json::to_string(&turn)?.as_bytes()]),
    )?;
    Ok(())
}

/// `pieces` joined, as one line.
fn line(pieces: &[&[u8]]) -> Vec<u8> {
    [pieces, &[b"\n"]].concat().concat()
}

/// Appends `bytes` to the file `path`, creating it if missing.
fn append(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| format!("appending to {}", path.display()))
}

/// Starts the fake again in a session of its own, sharing its standard
/// output and error, and waits until that has written its PID to `pid`.
#[expect(
    clippy::disallowed_methods,
    reason = "a fake program, which keeps the real time of what it stands for"
)]
pub(crate) fn leave_in_own_session(pid: &Path) -> anyhow::Result<()> {
    let mut left = Command::new(std::env::current_exe()?)
        .arg(OWN_SESSION)
        .arg(pid)
        .stdin(Stdio::null())
        .spawn()?;
    while !pid.exists() {
        if let Some(status) = left.try_wait()? {
            bail!("the process left in its own session exited first, {status}");
        }
        std::thread::sleep(POLL);
    }
    Ok(())
}

/// Moves into a session of its own, writes its PID to `pid`, which appears
/// whole, and sleeps.
#[expect(
    clippy::disallowed_methods,
    reason = "a fake program, which keeps the real time of what it stands for"
)]
pub(crate) fn in_own_session(pid: &Path) -> anyhow::Result<()> {
    rustix::process::setsid()?;
    let mut writing = pid.as_os_str().to_owned();
    writing.push(".writing");
    std::fs::write(&writing, format!("{}\n", std::process::id()))?;
    std::fs::rename(&writing, pid)?;
    std::thread::sleep(LEFT_FOR);
    Ok(())
}
