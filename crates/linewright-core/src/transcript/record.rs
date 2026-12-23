//! The lines of a session's [`OUTPUT`](super::OUTPUT): Linewright's own
//! records of what happened in the session, which every harness writes in
//! place of its program's native stream.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Held, MaintenanceStatus, StartedBy, StartedFrom};
use crate::domain::Timestamp;

/// A line of a session's output. A line that does not read as one is
/// skipped.
///
/// The agent's records each say `at` when their event happened, where the
/// harness says. Their thread is the agent whose work they are of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Record {
    /// The session started from `from`: written first, and again where
    /// the session starts fresh after all.
    #[serde(rename = "linewright-session-start")]
    SessionStarted {
        at: Timestamp,
        #[serde(flatten)]
        from: StartedFrom,
    },
    /// A turn started, by what started it.
    #[serde(rename = "linewright-turn")]
    Turn {
        started_at: Timestamp,
        started_by: StartedBy,
    },
    /// The agent's output for its turn ended.
    #[serde(rename = "linewright-turn-ended")]
    TurnEnded { at: Timestamp },
    /// The session's clone started being made.
    #[serde(rename = "linewright-clone")]
    CloneStarted { at: Timestamp },
    /// The session's clone was made, unless there is an `error`.
    #[serde(rename = "linewright-clone-ended")]
    CloneEnded {
        at: Timestamp,
        duration_seconds: f64,
        error: Option<String>,
    },
    /// The maintenance command, redacted, started.
    #[serde(rename = "linewright-setup")]
    MaintenanceStarted { at: Timestamp, command: String },
    /// The maintenance command ended, once its output is all kept.
    #[serde(rename = "linewright-setup-ended")]
    MaintenanceEnded {
        at: Timestamp,
        status: MaintenanceStatus,
        duration_seconds: f64,
    },
    /// A wait for the usage limit began or, while one goes on, its reset
    /// time was stated again.
    #[serde(rename = "linewright-usage-limit")]
    Waiting {
        at: Timestamp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<Timestamp>,
    },
    #[serde(rename = "linewright-usage-limit-ended")]
    Waited { at: Timestamp },
    /// The session ended, whatever its outcome.
    #[serde(rename = "linewright-session-ended")]
    SessionEnded { at: Timestamp },
    /// The agent began its turn's work in `dir`, its clone, where it says.
    Began {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    /// The agent said `text`.
    Message {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        #[serde(default, skip_serializing_if = "Thread::is_main")]
        thread: Thread,
        text: String,
    },
    /// The agent was told `text`, other than by a prompt.
    Context {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        #[serde(default, skip_serializing_if = "Thread::is_main")]
        thread: Thread,
        text: String,
    },
    /// The agent is thinking, and has not ended its thought yet.
    Thinking {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        #[serde(default, skip_serializing_if = "Thread::is_main")]
        thread: Thread,
    },
    /// The agent ended a thought `at`, holding `held` of it.
    Thought {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        #[serde(default, skip_serializing_if = "Thread::is_main")]
        thread: Thread,
        held: Held,
    },
    /// The agent called `tool`, as it names it, with `input`, whose main
    /// argument is `argument`, as its tool kind gives it, in full.
    Call {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        #[serde(default, skip_serializing_if = "Thread::is_main")]
        thread: Thread,
        id: String,
        tool: String,
        argument: String,
        input: Value,
    },
    /// The call `id` returned `text`, with `other` content and `details`,
    /// as `outcome` says.
    Returned {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        other: Vec<Value>,
        #[serde(default, skip_serializing_if = "Value::is_null")]
        details: Value,
        outcome: Outcome,
    },
    /// The call `id`, which went on in the background, ended there as
    /// `how` says, such as "completed".
    BackgroundEnded {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        id: String,
        how: String,
    },
    /// An event of the harness's that no other record covers, as the
    /// harness gave it.
    Event {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        value: Value,
    },
    /// A part of the agent's output that no other record covers, as the
    /// harness gave it.
    Other {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        #[serde(default, skip_serializing_if = "Thread::is_main")]
        thread: Thread,
        value: Value,
    },
}

impl Record {
    /// It as a line of the output, without its newline.
    pub fn line(&self) -> String {
        serde_json::to_string(self).expect("a record serializes")
    }

    /// It as a line of the output, if `line` reads as one.
    pub fn read(line: &str) -> Option<Record> {
        serde_json::from_str(line).ok()
    }

    /// When an agent's record says it happened, if it says.
    pub(crate) fn at(&self) -> Option<Timestamp> {
        match self {
            Record::Began { at, .. }
            | Record::Message { at, .. }
            | Record::Context { at, .. }
            | Record::Thinking { at, .. }
            | Record::Thought { at, .. }
            | Record::Call { at, .. }
            | Record::Returned { at, .. }
            | Record::BackgroundEnded { at, .. }
            | Record::Event { at, .. }
            | Record::Other { at, .. } => *at,
            Record::SessionStarted { .. }
            | Record::Turn { .. }
            | Record::TurnEnded { .. }
            | Record::CloneStarted { .. }
            | Record::CloneEnded { .. }
            | Record::MaintenanceStarted { .. }
            | Record::MaintenanceEnded { .. }
            | Record::Waiting { .. }
            | Record::Waited { .. }
            | Record::SessionEnded { .. } => None,
        }
    }

    /// The thread an agent's record names, if it names one.
    pub(crate) fn thread(&self) -> Option<&Thread> {
        match self {
            Record::Message { thread, .. }
            | Record::Context { thread, .. }
            | Record::Thinking { thread, .. }
            | Record::Thought { thread, .. }
            | Record::Call { thread, .. }
            | Record::Other { thread, .. } => Some(thread),
            Record::SessionStarted { .. }
            | Record::Turn { .. }
            | Record::TurnEnded { .. }
            | Record::CloneStarted { .. }
            | Record::CloneEnded { .. }
            | Record::MaintenanceStarted { .. }
            | Record::MaintenanceEnded { .. }
            | Record::Waiting { .. }
            | Record::Waited { .. }
            | Record::SessionEnded { .. }
            | Record::Began { .. }
            | Record::Returned { .. }
            | Record::BackgroundEnded { .. }
            | Record::Event { .. } => None,
        }
    }
}

/// Whose work an agent's record is of.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Thread {
    #[default]
    Main,
    /// The sub-agent that the call `call` started.
    SubAgent { call: String },
}

impl Thread {
    fn is_main(&self) -> bool {
        *self == Thread::Main
    }
}

/// How a call that returned went: what its account is made from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// It returned an error: a shell command its `exit` code, where it
    /// exited with one, and any other call its `error`.
    Failed { exit: Option<i32>, error: String },
    /// A shell command the agent interrupted.
    Interrupted,
    /// A shell command that went on in the background.
    MovedToBackground,
    /// A shell command that exited with 0, having written `lines` lines.
    Exited { lines: usize },
    /// A file read of `lines` lines.
    Read { lines: usize },
    /// A file write of `lines` lines.
    Wrote { lines: usize },
    /// A file or notebook edit.
    Edited,
    /// A skill load.
    Loaded,
    /// A sub-agent call whose sub-agent finished, having called `tool_uses`
    /// tools in `seconds`, where the harness says.
    SubAgentDone {
        tool_uses: u64,
        seconds: Option<u64>,
    },
    /// A sub-agent call whose sub-agent went on in the background.
    SubAgentInBackground,
    /// Any other call: it said its result.
    Said,
}

impl Outcome {
    pub fn failed(&self) -> bool {
        matches!(self, Outcome::Failed { .. })
    }

    /// Whether the call went on in the background as it returned.
    pub fn goes_on_in_background(&self) -> bool {
        matches!(
            self,
            Outcome::MovedToBackground | Outcome::SubAgentInBackground
        )
    }
}

/// What turns a harness's native stream into records, line by line, as a
/// turn runs, with what it has read of the stream before.
pub trait Translator: Send {
    /// The records of `native`, a line of the harness's stream, in order.
    fn line(&mut self, native: &str) -> Vec<Record>;
}

/// What makes a fresh translator of a harness's native stream.
pub type NewTranslator = fn() -> Box<dyn Translator>;

/// `output`, which holds a harness's native stream among records, as
/// records alone, one to a line: each line that reads as a record as it is,
/// and each other line as the records `translator` makes of it.
pub fn as_records(output: &str, translator: &mut dyn Translator) -> String {
    let mut records = String::new();
    for line in output.lines() {
        if Record::read(line).is_some() {
            records.push_str(line);
            records.push('\n');
            continue;
        }
        for record in translator.line(line) {
            records.push_str(&record.line());
            records.push('\n');
        }
    }
    records
}

/// The translator of a harness whose stream is records already: it keeps
/// each line that reads as one.
#[derive(Default)]
pub struct Records;

impl Translator for Records {
    fn line(&mut self, native: &str) -> Vec<Record> {
        Record::read(native).into_iter().collect()
    }
}
