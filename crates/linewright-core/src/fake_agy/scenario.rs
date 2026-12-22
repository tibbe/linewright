//! What the fake `agy` does, read from `<the fake's path>.json`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::fake_claude::scenario::STAGE_VARIABLE;

/// The conversation the fake's turns are of when it is not told to go on
/// in one.
pub const CONVERSATION: &str = "0a9b8c7d-6e5f-4a3b-8c2d-1e0f9a8b7c6d";

/// The steps the fake carries out, in order, on each invocation; running out
/// of steps exits 0.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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
}

/// One thing the fake does.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Step {
    /// As the fake `claude`'s [`Log`](crate::fake_claude::scenario::Step::Log),
    /// the prompt being the text of the `user` events it read.
    Log { dir: PathBuf },
    /// Streams the `init` event of its conversation: the one after
    /// `--conversation`, or else [`CONVERSATION`], with the model after
    /// `--model`, if any:
    /// <https://antigravity.google/docs/cli/headless#streaming-json>.
    Init,
    /// Each event as one JSON line on standard output.
    Stream(Vec<Value>),
    /// The text on standard error.
    Stderr(String),
    /// Streams the `agent_response` step of its conversation saying `result`
    /// as JSON text, with `usage`, then the `result` of a turn that
    /// succeeded saying the same, with the same `usage`:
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
