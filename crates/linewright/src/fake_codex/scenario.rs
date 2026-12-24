//! What the fake `codex` does, read from `<the fake's path>.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::fake_claude::scenario::STAGE_VARIABLE;

/// The steps the fake carries out on each `turn/start` it is sent, once it
/// has answered it, told the turn started and completed its prompt; running
/// out of steps, it reads on until its standard input ends, and exits 0.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Scenario {
    pub turn: Vec<Step>,
    /// In place of `turn` and `stages`, the steps of a turn in a thread the
    /// fake resumed.
    #[serde(default)]
    pub resumed: Option<Vec<Step>>,
    /// In place of `turn` and `stages`, the steps of a turn in a thread the
    /// fake forked.
    #[serde(default)]
    pub forked: Option<Vec<Step>>,
    /// Whether the fake's `thread/fork` keeps every turn of the thread it
    /// forks, as a Codex that ignores `lastTurnId` would.
    #[serde(default)]
    pub fork_ignores_last_turn_id: bool,
    /// In place of `turn`, the steps for the stage [`STAGE_VARIABLE`]
    /// names.
    #[serde(default)]
    pub stages: BTreeMap<String, Vec<Step>>,
    /// The account's rate limits, a `RateLimitSnapshot`, that the fake
    /// answers `account/rateLimits/read` with; where it is `None`, the fake
    /// refuses the request, as Codex does where it is signed in with an API
    /// key: <https://developers.openai.com/codex/app-server#auth-endpoints>.
    #[serde(default)]
    pub rate_limits: Option<Value>,
    /// The rate limits of each of the account's limits, by its ID, that the
    /// fake answers `account/rateLimits/read` with beside `rate_limits`.
    #[serde(default)]
    pub rate_limits_by_limit_id: Option<Value>,
    /// The model the fake's threads run on, in place of the one each is
    /// asked for.
    #[serde(default)]
    pub model: Option<String>,
    /// How far ahead of the system's clock the times the fake tells are, in
    /// milliseconds, so that it tells the time of a clock ahead of the
    /// system's.
    #[serde(default)]
    pub stamped_ahead_millis: Option<i64>,
}

/// The ID the fake gives the `n`th thread it keeps, from 1, as Codex gives
/// a `UUIDv7`.
pub fn thread_id(n: usize) -> String {
    format!("019b6f00-0000-7000-8000-{n:012}")
}

/// The ID the fake gives the `n`th turn of all the threads it keeps, from 1.
pub fn turn_id(n: usize) -> String {
    format!("019b6f00-0000-7000-9000-{n:012}")
}

/// The ID the fake gives the `n`th sub-agent it spawns, from 1.
pub fn sub_agent_thread(n: usize) -> String {
    format!("019b6f00-0000-7000-c000-{n:012}")
}

/// The ID the fake gives the turn of the `n`th sub-agent it spawns, from 1.
pub fn sub_agent_turn(n: usize) -> String {
    format!("019b6f00-0000-7000-d000-{n:012}")
}

/// The ID of a thread other than the turn's that a scenario's steps may
/// tell items in, which the fake neither keeps nor spawns.
pub const SUB_AGENT_THREAD: &str = "019b6f00-0000-7000-a000-000000000001";

/// What the fake appends to the path it was invoked by to name the file of
/// its [`Threads`].
pub const THREADS_SUFFIX: &str = ".threads.json";

/// What the fake appends to the path it was invoked by to name the file it
/// appends each line it reads to.
pub const RECEIVED_SUFFIX: &str = ".received.jsonl";

/// The threads the fake keeps, by their IDs, as Codex keeps its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Threads(pub BTreeMap<String, KeptThread>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptThread {
    pub model: String,
    pub turns: Vec<KeptTurn>,
    /// What all the thread's model requests used, those of the thread it
    /// was forked from included.
    #[serde(default)]
    pub usage: Usage,
}

/// What model requests used, as Codex's `TokenUsageBreakdown` counts it:
/// the input includes the cached input and the cache-write input, and the
/// output includes the reasoning output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub input: u64,
    pub cached_input: u64,
    pub cache_write_input: u64,
    pub output: u64,
    pub reasoning_output: u64,
}

impl Usage {
    /// What `self` and `other` used together.
    #[must_use]
    pub fn plus(self, other: Usage) -> Usage {
        Usage {
            input: self.input + other.input,
            cached_input: self.cached_input + other.cached_input,
            cache_write_input: self.cache_write_input + other.cache_write_input,
            output: self.output + other.output,
            reasoning_output: self.reasoning_output + other.reasoning_output,
        }
    }
}

/// A turn of a thread the fake keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptTurn {
    pub id: String,
    /// The prompt the turn was sent.
    pub prompt: String,
    /// The text of each of the agent's messages in the turn, in order.
    pub messages: Vec<String>,
}

impl Threads {
    /// The threads the fake at `program` keeps, none where it has kept
    /// none.
    ///
    /// # Panics
    ///
    /// Where the file of them cannot be read or parsed.
    pub fn of(program: &Path) -> Threads {
        Threads::read(&suffixed(program, THREADS_SUFFIX)).expect("the fake's threads read")
    }

    /// The threads kept in the file `path`, none where there is no such
    /// file.
    ///
    /// # Errors
    ///
    /// Where the file cannot be read or parsed.
    pub fn read(path: &Path) -> anyhow::Result<Threads> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("parsing the threads {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Threads::default()),
            Err(e) => Err(e).with_context(|| format!("reading the threads {}", path.display())),
        }
    }

    /// Keeps the threads in the file `path`, replacing it whole.
    ///
    /// # Errors
    ///
    /// Where the file cannot be written.
    pub fn write(&self, path: &Path) -> anyhow::Result<()> {
        let mut written = path.as_os_str().to_os_string();
        written.push(".new");
        std::fs::write(&written, serde_json::to_string(self)?)
            .and_then(|()| std::fs::rename(&written, path))
            .with_context(|| format!("writing the threads {}", path.display()))
    }

    /// How many turns they hold, a turn a fork copied counted once.
    pub fn turns(&self) -> usize {
        self.0
            .values()
            .flat_map(|thread| &thread.turns)
            .map(|turn| &turn.id)
            .collect::<BTreeSet<_>>()
            .len()
    }
}

/// Each message the fake at `program` has read, in order, across all its
/// invocations.
///
/// # Panics
///
/// Where the file of them cannot be read, or holds a line that is not JSON.
pub fn received(program: &Path) -> Vec<Value> {
    match std::fs::read_to_string(suffixed(program, RECEIVED_SUFFIX)) {
        Ok(text) => text
            .lines()
            .map(|line| serde_json::from_str(line).expect("the fake read JSON"))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => panic!("reading what the fake read: {e}"),
    }
}

fn suffixed(program: &Path, suffix: &str) -> PathBuf {
    let mut path = program.as_os_str().to_os_string();
    path.push(suffix);
    PathBuf::from(path)
}

/// One thing the fake does in a turn.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Step {
    /// As the fake `claude`'s [`Log`](crate::fake_claude::scenario::Step::Log),
    /// the prompt being the text of the turn's input.
    Log { dir: PathBuf },
    /// Tells an `agentMessage` item of the turn started and completed,
    /// saying `text`, in the turn's thread, or in `thread` where it is
    /// given, keeping it in the turn where it is in the turn's thread:
    /// <https://developers.openai.com/codex/app-server#items>.
    AgentMessage {
        text: String,
        #[serde(default)]
        thread: Option<String>,
    },
    /// Tells a model request used `usage`, in the turn's thread, or in
    /// `thread` where it is given, with `thread/tokenUsage/updated`: its
    /// `last` is `usage`, and its `total` all the thread's requests have
    /// used, those of its earlier turns included. A thread the fake keeps
    /// keeps its total, a fork starts from the total of the thread it
    /// forked, and a resumed thread tells it restored.
    TokenUsage {
        usage: Usage,
        #[serde(default)]
        thread: Option<String>,
    },
    /// Tells `item` of the turn started, in the turn's thread, or in
    /// `thread` where it is given.
    Started {
        item: Value,
        #[serde(default)]
        thread: Option<String>,
    },
    /// Tells `item` of the turn completed, in the turn's thread, or in
    /// `thread` where it is given.
    Completed {
        item: Value,
        #[serde(default)]
        thread: Option<String>,
    },
    /// Spawns a sub-agent of `role`, sent `prompt`, in a thread of its own,
    /// [`sub_agent_thread`] of its number, as a `collabAgentToolCall` of the
    /// turn's thread that completes once the thread has started, and
    /// carries out `steps` in a turn of that thread, which then completes.
    SubAgent {
        #[serde(default)]
        role: Option<String>,
        prompt: String,
        steps: Vec<Step>,
    },
    /// Each message as one JSON line on standard output.
    Stream(Vec<Value>),
    /// Sends the request of `method` with `params`, and reads on until it
    /// is answered.
    Request { method: String, params: Value },
    /// Tells the turn completed.
    Complete,
    /// Tells the turn failed with the error `message`, whose error info is
    /// `info`, such as `"usageLimitExceeded"` or
    /// `{"httpConnectionFailed": {"httpStatusCode": 502}}`.
    Fail { info: Value, message: String },
    /// Tells the turn was interrupted.
    Interrupt,
    /// Tells the account's rate limits were updated to the
    /// `RateLimitSnapshot` given:
    /// <https://developers.openai.com/codex/app-server#auth-endpoints>.
    RateLimits(Value),
    /// Tells of the error `message` in the turn, whose error info is
    /// `info`, and whether Codex retries the request that failed, as it
    /// does a request refused for a per-minute rate limit.
    Error {
        info: Value,
        message: String,
        will_retry: bool,
    },
    /// The text on standard error.
    Stderr(String),
    /// Writes `contents` to `path`, relative to the directory the fake runs
    /// in, and commits it there with `message`.
    Commit {
        path: PathBuf,
        contents: String,
        message: String,
    },
    /// Rings the [`Bell`](linewright_core::testing::Bell) at the path.
    Ring(PathBuf),
    /// Waits at the [`Turnstile`](linewright_core::testing::Turnstile) at the path
    /// until it lets it through.
    WaitFor(PathBuf),
    /// Sleeps this many milliseconds.
    Sleep(u64),
    /// As the fake `claude`'s
    /// [`LeaveInOwnSession`](crate::fake_claude::scenario::Step::LeaveInOwnSession).
    LeaveInOwnSession { pid: PathBuf },
    /// Sleeps until killed, for at most 300 s.
    Hang,
    /// Exits with the status.
    Exit(i32),
}
