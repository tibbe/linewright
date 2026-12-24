//! What the fake `claude` does, read from `<the fake's path>.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::Timestamp;

/// The variable that names the stage a session is in, for the fake to take
/// that stage's steps from [`Scenario::stages`].
pub const STAGE_VARIABLE: &str = "FAKE_CLAUDE_STAGE";

/// The steps the fake carries out, in order, on each invocation; running out
/// of steps exits 0.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scenario {
    /// On `claude --version`.
    pub version: Vec<Step>,
    /// On any other invocation, once it has read standard input to its end.
    pub turn: Vec<Step>,
    /// In place of `turn`, the steps for the stage [`STAGE_VARIABLE`] names.
    #[serde(default)]
    pub stages: BTreeMap<String, Vec<Step>>,
    /// When given, in place of the others, the steps of a turn that forks
    /// a copied record into a new session, as `--fork-session` asks.
    #[serde(default)]
    pub forked: Option<Vec<Step>>,
    /// When given, each event streamed with no `timestamp` gets one, as
    /// Claude Code stamps its events: the time it is streamed, this many
    /// milliseconds on, so that it tells the time of a clock ahead of the
    /// system's.
    #[serde(default)]
    pub stamped_ahead_millis: Option<i64>,
}

impl Default for Scenario {
    /// Answers `--version` with `fake claude`, and does nothing on a turn.
    fn default() -> Self {
        Scenario {
            version: vec![Step::Say("fake claude".into())],
            turn: Vec::new(),
            stages: BTreeMap::new(),
            forked: None,
            stamped_ahead_millis: None,
        }
    }
}

/// One thing the fake does.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Step {
    /// One line on standard output.
    Say(String),
    /// Each event as one JSON line on standard output.
    Stream(Vec<Value>),
    /// The text on standard error.
    Stderr(String),
    /// Appends its arguments, each as [`logged_arg`] gives it on a line of
    /// its own, and then a blank line, to `dir/args.log`, which
    /// [`logged_args`] reads, `TMPDIR=…` to `dir/tmpdir.log`, `$CLAUDE_CODE_SHELL` to
    /// `dir/shell.log` and the turn as a [`LoggedTurn`] line to
    /// `dir/turns.jsonl`, and writes the environment it was spawned with as
    /// `NAME=value` lines over `dir/env.log`.
    Log { dir: PathBuf },
    /// Appends `entry` as a line to `projects/<session>.jsonl`, the session
    /// being the argument after `--session-id`, or else after `--resume`.
    /// On a turn that forks a copied record, as `--fork-session` asks, a
    /// session with no transcript yet starts with the record's lines, as
    /// Claude Code copies them.
    Keep { projects: PathBuf, entry: Value },
    /// Streams a top-level assistant message that is `result` as JSON text,
    /// then the `result` event of a turn that finished saying the same:
    /// <https://code.claude.com/docs/en/agent-sdk/typescript#sdkassistantmessage>,
    /// <https://code.claude.com/docs/en/headless>.
    Answer { result: Value },
    /// Waits at the [`Turnstile`](crate::testing::Turnstile) at the path
    /// until it lets it through.
    WaitFor(PathBuf),
    /// Rings the [`Bell`](crate::testing::Bell) at the path.
    Ring(PathBuf),
    /// Writes its process group's ID to the file.
    WriteProcessGroup(PathBuf),
    /// Writes its own process ID to the file.
    WriteProcessId(PathBuf),
    /// Starts a process in a session of its own that sleeps 300 s, and
    /// writes that process's PID to `pid`.
    LeaveInOwnSession { pid: PathBuf },
    /// Starts a process in the background that shares its standard output
    /// and sleeps 300 s.
    LeaveHoldingOutput,
    /// Sleeps this many milliseconds.
    Sleep(u64),
    /// Waits for the usage limit in its turn, as a prototype of Claude Code
    /// 2.1.323 with its retry watchdog was seen to (#1765): streams a
    /// `rate_limit_event` that says the limit refused the request, and resets
    /// at `resets_at` or at a time not stated, then a `keep_alive` and a
    /// `system/api_retry` at once and then every `retry_every_millis`, the
    /// retry's `retry_delay_ms`
    /// counting down to the reset, until the
    /// [`Turnstile`](crate::testing::Turnstile) at `lifts` lets it through.
    /// The steps after it are the reply.
    WaitForUsageLimit {
        resets_at: Option<Timestamp>,
        lifts: PathBuf,
        #[serde(default = "watchdog_retry_every_millis")]
        retry_every_millis: u64,
    },
    /// Writes `contents` to `path`, relative to the directory the fake runs
    /// in, and commits it there with `message`.
    Commit {
        path: PathBuf,
        contents: String,
        message: String,
    },
    /// Sleeps until killed, for at most 300 s.
    Hang,
    /// Sleeps until killed, with no bound.
    Hold,
    /// Exits with the status.
    Exit(i32),
}

/// A turn as [`Step::Log`] logs it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoggedTurn {
    /// The directory the turn ran in.
    pub dir: PathBuf,
    /// What it read on its standard input.
    pub prompt: String,
}

/// `arg` as `args.log` has it on its line: with each backslash, line feed
/// and carriage return escaped by a backslash, so that an argument of
/// several lines keeps to one.
pub fn logged_arg(arg: &str) -> String {
    arg.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

/// The arguments of each turn that the fake logged to `dir/args.log`, each
/// as the fake was given it.
pub fn logged_args(dir: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(dir.join("args.log"))
        .unwrap()
        .split_terminator("\n\n")
        .map(|turn| turn.split('\n').map(unescaped).collect())
        .collect()
}

/// `line` with what [`logged_arg`] escaped put back.
fn unescaped(line: &str) -> String {
    let mut arg = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            arg.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => arg.push('\n'),
            Some('r') => arg.push('\r'),
            Some(escaped) => arg.push(escaped),
            None => arg.push(c),
        }
    }
    arg
}

/// How often Claude Code's retry watchdog retries a request the usage limit
/// refused.
fn watchdog_retry_every_millis() -> u64 {
    30_000
}
