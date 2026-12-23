//! What the fake `agy` does, read from `<the fake's path>.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::fake_claude::scenario::STAGE_VARIABLE;

/// The conversation the fake's turns are of when it is not told to go on
/// in one.
pub const CONVERSATION: &str = "0a9b8c7d-6e5f-4a3b-8c2d-1e0f9a8b7c6d";

/// The steps the fake carries out, in order, on each invocation; running out
/// of steps exits 0.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scenario {
    /// On any invocation but `agy --version`, which says `fake agy`, once it
    /// has read standard input to its end.
    pub turn: Vec<Step>,
    /// In place of `turn`, the steps of a turn that goes on in a
    /// conversation, given `--conversation`.
    #[serde(default)]
    pub resumed: Option<Vec<Step>>,
    /// In place of `turn` and `resumed`, the steps for the stage
    /// [`STAGE_VARIABLE`] names.
    #[serde(default)]
    pub stages: BTreeMap<String, Vec<Step>>,
    /// The version `agy acp` names itself in its answer to `initialize`.
    #[serde(default = "acp_version")]
    pub version: String,
}

impl Default for Scenario {
    fn default() -> Scenario {
        Scenario {
            turn: Vec::new(),
            resumed: None,
            stages: BTreeMap::new(),
            version: acp_version(),
        }
    }
}

/// The version of `agy` whose `agy acp` the fake stands in for, where its
/// scenario does not say.
pub fn acp_version() -> String {
    "1.6.3".into()
}

/// What the fake appends to the path it was invoked by to name the file of
/// its [`Conversations`].
pub const CONVERSATIONS_SUFFIX: &str = ".conversations.json";

/// The conversations the fake keeps, by their IDs, as `agy` keeps its own:
/// each turn of print mode that streams [`Step::Init`] is a turn of its
/// conversation, and `agy acp` loads and forks them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Conversations(pub BTreeMap<String, Vec<ConversationTurn>>);

impl Conversations {
    /// The conversations the fake at `program` keeps, none where it has
    /// kept none.
    ///
    /// # Panics
    ///
    /// Where the file of them cannot be read or parsed.
    pub fn of(program: &Path) -> Conversations {
        let mut path = program.as_os_str().to_os_string();
        path.push(CONVERSATIONS_SUFFIX);
        Conversations::read(Path::new(&path)).expect("the fake's conversations read")
    }

    /// The conversations kept in the file `path`, none where there is no
    /// such file.
    ///
    /// # Errors
    ///
    /// Where the file cannot be read or parsed.
    pub fn read(path: &Path) -> anyhow::Result<Conversations> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("parsing the conversations {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Conversations::default()),
            Err(e) => {
                Err(e).with_context(|| format!("reading the conversations {}", path.display()))
            }
        }
    }

    /// Keeps the conversations in the file `path`, replacing it whole, so
    /// that a reader finds either the earlier conversations or these.
    ///
    /// # Errors
    ///
    /// Where the file cannot be written.
    pub fn write(&self, path: &Path) -> anyhow::Result<()> {
        let mut written = path.as_os_str().to_os_string();
        written.push(".new");
        std::fs::write(&written, serde_json::to_string(self)?)
            .and_then(|()| std::fs::rename(&written, path))
            .with_context(|| format!("writing the conversations {}", path.display()))
    }
}

/// A turn of a conversation the fake keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationTurn {
    /// The prompt the turn was sent.
    pub prompt: String,
    /// The IDs of the agent's messages in the turn, in order, such as
    /// `step-1`, numbered as `agy` numbers a conversation's steps: the
    /// user's message of each turn, then each message of the agent's.
    pub messages: Vec<String>,
}

/// One thing the fake does.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Step {
    /// As the fake `claude`'s [`Log`](crate::fake_claude::scenario::Step::Log),
    /// the prompt being the text of the `user` events it read.
    Log { dir: PathBuf },
    /// Streams the `init` event of its conversation: the one after
    /// `--conversation`, or else [`CONVERSATION`] begun anew, with the model
    /// after `--model`, if any, and keeps the turn in its
    /// [`Conversations`]:
    /// <https://antigravity.google/docs/cli/headless#streaming-json>.
    Init,
    /// Each event as one JSON line on standard output.
    Stream(Vec<Value>),
    /// The text on standard error.
    Stderr(String),
    /// Streams the `agent_response` step of its conversation saying `result`
    /// as JSON text, with `usage`, then the `result` of a turn that
    /// succeeded saying the same, with the same `usage`, keeping the
    /// message in the turn that [`Step::Init`] kept, if any:
    /// <https://antigravity.google/docs/cli/headless#streaming-json>.
    Answer {
        result: Value,
        #[serde(default = "answered_usage")]
        usage: Value,
    },
    /// Ends the turn for the usage limit as Antigravity CLI 1.2.14 was seen
    /// to: an `error_message` step, a `result` whose `error` is the quota's,
    /// saying `Resets in` `resets_in` where given, an `AGY_ERROR` line on
    /// standard error, and exit status 3
    /// (<https://github.com/google-antigravity/antigravity-cli/issues/1018>).
    UsageLimit { resets_in: Option<String> },
    /// Writes `contents` to `path`, relative to the directory the fake runs
    /// in, and commits it there with `message`.
    Commit {
        path: PathBuf,
        contents: String,
        message: String,
    },
    /// Waits at the [`Turnstile`](crate::testing::Turnstile) at the path
    /// until it lets it through.
    WaitFor(PathBuf),
    /// Sleeps this many milliseconds.
    Sleep(u64),
    /// Sleeps until killed, for at most 300 s.
    Hang,
    /// Exits with the status.
    Exit(i32),
}

/// The tokens an [`Step::Answer`] used, where its scenario does not say.
pub fn answered_usage() -> Value {
    serde_json::json!({
        "input_tokens": 1000,
        "output_tokens": 200,
        "thinking_tokens": 150,
        "cache_read_tokens": 500,
        "total_tokens": 1200,
    })
}
