//! The CLI's layout of a transcript: its lines, as text and as JSON.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::num::NonZeroUsize;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::said::{self, Accounted, Head, Label, Reader, Said, Span, Written};
use super::{
    CallResult, Change, Changed, Clock, CloneEnded, Course, End, Entry, EntryAt, Feed, Held,
    INTERRUPTED, Layout, Live, Maintenance, MaintenanceEnded, MaintenanceStatus, Numbering, Place,
    Prompt, RUNNING, ReadTo, START, Session, SessionClone, SessionRecord, SessionStart,
    StartedFrom, Transcript, Turn, Upto, Wait, WaitPlace, WaitsShown, What, whole_seconds,
};
use crate::domain::Timestamp;
use crate::runs::RunId;
use crate::status::Paint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verbosity {
    Compact,
    Full,
}

impl Verbosity {
    pub fn of(verbose: bool) -> Verbosity {
        if verbose {
            Verbosity::Full
        } else {
            Verbosity::Compact
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Line {
    Header(Header),
    Entry(Box<Stamped>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Header {
    Run {
        run: RunId,
        sessions: usize,
    },
    Session {
        session: usize,
        started_at: Option<Timestamp>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Stamped {
    #[serde(flatten)]
    pub(crate) stamp: Stamp,
    #[serde(flatten)]
    pub(crate) what: EntryLine,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct Stamp {
    /// The session's number in the run, from 1.
    pub(crate) session: usize,
    pub(crate) at: Option<Timestamp>,
    /// Since the session started.
    pub(crate) elapsed_seconds: Option<i64>,
    #[serde(flatten)]
    pub(crate) under: Under,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "UnderFields", into = "UnderFields")]
pub(crate) enum Under {
    Session,
    SubAgent { depth: NonZeroUsize, parent: String },
}

impl Under {
    fn depth(&self) -> usize {
        match self {
            Under::Session => 0,
            Under::SubAgent { depth, .. } => depth.get(),
        }
    }

    fn sub_agent(&self, call: &str) -> Under {
        Under::SubAgent {
            depth: NonZeroUsize::MIN.saturating_add(self.depth()),
            parent: call.to_string(),
        }
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct UnderFields {
    depth: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_tool_use_id: Option<String>,
}

impl From<Under> for UnderFields {
    fn from(under: Under) -> UnderFields {
        UnderFields {
            depth: under.depth(),
            parent_tool_use_id: match under {
                Under::Session => None,
                Under::SubAgent { parent, .. } => Some(parent),
            },
        }
    }
}

impl TryFrom<UnderFields> for Under {
    type Error = &'static str;

    fn try_from(fields: UnderFields) -> Result<Under, &'static str> {
        match (NonZeroUsize::new(fields.depth), fields.parent_tool_use_id) {
            (None, None) => Ok(Under::Session),
            (Some(depth), Some(parent)) => Ok(Under::SubAgent { depth, parent }),
            (None, Some(_)) => Err("a line of the session's own work must have no parent call"),
            (Some(_), None) => Err("a line of a sub-agent's work must have a parent call"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub(crate) enum EntryLine {
    /// A stage's prompt: its first line, and the whole of it in full.
    /// `stage` is `None` for a prompt that no stage sent, such as a
    /// scorer's.
    Prompt {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stage: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    FollowUp {
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    Message {
        text: String,
    },
    Thought(ThoughtLine),
    WorkedFor(Span),
    Context {
        text: String,
    },
    Event {
        event: Value,
    },
    Other {
        other: Value,
    },
    Tool(ToolLine),
    /// Where its session started from: the run whose session it continues,
    /// or why it started fresh.
    SessionStart(StartedFrom),
    Clone(CloneLine),
    Maintenance(SessionMaintenanceLine),
    /// A wait for the usage limit that has ended, and how long it lasted,
    /// where that is known.
    Waited {
        duration_seconds: Option<f64>,
    },
}

/// A thought's line: how long it went on and, in full, what its record
/// holds of it, if anything.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct ThoughtLine {
    #[serde(flatten)]
    pub(crate) span: Span,
    /// Its thinking's text, or the agent's block that holds it encrypted,
    /// by the names `logs --json` gives them.
    #[serde(flatten)]
    pub(crate) in_full: Option<ThoughtInFull>,
}

/// What a thought's line in full shows of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ThoughtInFull {
    Text(String),
    /// The agent's block that holds it encrypted.
    Other(Value),
}

/// The `account` key of a line of an entry whose fields as JSON hold how far
/// it ran, `course`: there only for one that was interrupted.
fn interrupted<T>(course: &Course<T>) -> Option<String> {
    matches!(course, Course::Interrupted).then(|| INTERRUPTED.to_string())
}

/// `ended` as far as an entry's line as JSON says it ran: running when it
/// says neither, unless its `account` says it was interrupted.
fn course_of<T>(ended: Option<T>, account: Option<String>) -> Result<Course<T>, &'static str> {
    match (ended, account) {
        (None, None) => Ok(Course::Running),
        (Some(ended), None) => Ok(Course::Ended(ended)),
        (None, Some(account)) if account == INTERRUPTED => Ok(Course::Interrupted),
        (None, Some(_)) => Err("an entry's line may have an account only once interrupted"),
        (Some(_), Some(_)) => Err("an interrupted entry's line must say nothing of its end"),
    }
}

/// The line of the making of a session's clone: how it ended, once it has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "CloneFields", into = "CloneFields")]
pub(crate) struct CloneLine {
    pub(crate) course: Course<CloneEnded>,
}

/// A clone line as JSON: both null while the clone is being made or once it
/// was interrupted, and the error null when it was made.
#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct CloneFields {
    duration_seconds: Option<f64>,
    error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
}

impl From<CloneLine> for CloneFields {
    fn from(line: CloneLine) -> CloneFields {
        let account = interrupted(&line.course);
        match line.course {
            Course::Running | Course::Interrupted => CloneFields {
                duration_seconds: None,
                error: None,
                account,
            },
            Course::Ended(ended) => CloneFields {
                duration_seconds: Some(ended.duration_seconds),
                error: ended.error,
                account,
            },
        }
    }
}

impl TryFrom<CloneFields> for CloneLine {
    type Error = &'static str;

    fn try_from(fields: CloneFields) -> Result<CloneLine, &'static str> {
        let ended = match (fields.duration_seconds, fields.error) {
            (None, None) => None,
            (Some(duration_seconds), error) => Some(CloneEnded {
                duration_seconds,
                error,
            }),
            (None, Some(_)) => return Err("a clone line with an error must have a duration"),
        };
        Ok(CloneLine {
            course: course_of(ended, fields.account)?,
        })
    }
}

/// A build's line, as a maintenance command's: the command, and how it
/// ended once it has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "MaintenanceFields", into = "MaintenanceFields")]
pub struct BuildMaintenanceLine {
    pub command: String,
    pub ended: Option<MaintenanceEnded>,
}

/// A session's maintenance command's line: the command, and how far it ran.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "MaintenanceFields", into = "MaintenanceFields")]
pub(crate) struct SessionMaintenanceLine {
    pub(crate) command: String,
    pub(crate) course: Course<MaintenanceEnded>,
}

/// A maintenance line as JSON: what it holds once the command has ended is null
/// until then, and once it was interrupted.
#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct MaintenanceFields {
    command: String,
    status: Option<MaintenanceStatus>,
    duration_seconds: Option<f64>,
    output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
}

impl MaintenanceFields {
    fn of(command: String, ended: Option<MaintenanceEnded>, account: Option<String>) -> Self {
        MaintenanceFields {
            command,
            status: ended.as_ref().map(|ended| ended.status),
            duration_seconds: ended.as_ref().map(|ended| ended.duration_seconds),
            output: ended.map(|ended| ended.output),
            account,
        }
    }

    /// How the command ended, as the fields say, if they do.
    fn ended(&mut self) -> Result<Option<MaintenanceEnded>, &'static str> {
        match (
            self.status.take(),
            self.duration_seconds.take(),
            self.output.take(),
        ) {
            (None, None, None) => Ok(None),
            (Some(status), Some(duration_seconds), Some(output)) => Ok(Some(MaintenanceEnded {
                status,
                duration_seconds,
                output,
            })),
            _ => Err(
                "a maintenance line must have a status, a duration and an output, or none of them",
            ),
        }
    }
}

impl From<BuildMaintenanceLine> for MaintenanceFields {
    fn from(line: BuildMaintenanceLine) -> MaintenanceFields {
        MaintenanceFields::of(line.command, line.ended, None)
    }
}

impl TryFrom<MaintenanceFields> for BuildMaintenanceLine {
    type Error = &'static str;

    fn try_from(mut fields: MaintenanceFields) -> Result<BuildMaintenanceLine, &'static str> {
        if fields.account.is_some() {
            return Err("a build's maintenance line is never interrupted");
        }
        Ok(BuildMaintenanceLine {
            ended: fields.ended()?,
            command: fields.command,
        })
    }
}

impl From<SessionMaintenanceLine> for MaintenanceFields {
    fn from(line: SessionMaintenanceLine) -> MaintenanceFields {
        let account = interrupted(&line.course);
        let ended = match line.course {
            Course::Ended(ended) => Some(ended),
            Course::Running | Course::Interrupted => None,
        };
        MaintenanceFields::of(line.command, ended, account)
    }
}

impl TryFrom<MaintenanceFields> for SessionMaintenanceLine {
    type Error = &'static str;

    fn try_from(mut fields: MaintenanceFields) -> Result<SessionMaintenanceLine, &'static str> {
        Ok(SessionMaintenanceLine {
            course: course_of(fields.ended()?, fields.account)?,
            command: fields.command,
        })
    }
}

/// A tool call's line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "ToolFields", into = "ToolFields")]
pub(crate) struct ToolLine {
    pub(crate) tool_use_id: String,
    pub(crate) tool: String,
    pub(crate) argument: String,
    pub(crate) account: String,
    pub(crate) shown: ToolShown,
}

/// What a tool call's line shows beyond its account, by verbosity.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ToolShown {
    /// Whether it failed, once it has returned.
    Compact { error: Option<bool> },
    /// Its input, and what it returned once it has.
    Full {
        input: Value,
        returned: Option<CallResult>,
    },
}

impl ToolShown {
    /// Its parts as a transcript in full shows them, each with its label:
    /// none at compact verbosity.
    pub(crate) fn parts(&self) -> Vec<(Label, String)> {
        match self {
            ToolShown::Compact { .. } => vec![],
            ToolShown::Full { input, returned } => super::parts(input, returned.as_ref()),
        }
    }
}

impl ToolLine {
    /// How far it ran, as its account says.
    fn course(&self) -> Course<Accounted> {
        match (self.error(), self.account.as_str()) {
            (None, INTERRUPTED) => Course::Interrupted,
            (None, RUNNING) => Course::Running,
            (error, said) => Course::Ended(Accounted {
                said: said.into(),
                failed: error == Some(true),
            }),
        }
    }

    fn error(&self) -> Option<bool> {
        match &self.shown {
            ToolShown::Compact { error } => *error,
            ToolShown::Full { returned, .. } => returned.as_ref().map(|returned| returned.error),
        }
    }
}

/// A tool line as JSON: `error`, and in full `result`, `content` and
/// `details`, are null while the call runs, and `content` and `details`
/// also when it returned none. A compact line has none of the keys only a line
/// in full has.
#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct ToolFields {
    tool_use_id: String,
    tool: String,
    argument: String,
    account: String,
    error: Option<bool>,
    #[serde(default, skip_serializing_if = "InFull::is_absent")]
    input: InFull<Value>,
    #[serde(default, skip_serializing_if = "InFull::is_absent")]
    result: InFull<String>,
    #[serde(default, skip_serializing_if = "InFull::is_absent")]
    content: InFull<Vec<Value>>,
    #[serde(default, skip_serializing_if = "InFull::is_absent")]
    details: InFull<Value>,
}

/// A key only a tool line in full has: there in full, even when null.
#[derive(Default)]
enum InFull<T> {
    #[default]
    Absent,
    Null,
    Is(T),
}

impl<T> InFull<T> {
    fn is_absent(&self) -> bool {
        matches!(self, InFull::Absent)
    }

    fn or_null(value: Option<T>) -> InFull<T> {
        value.map_or(InFull::Null, InFull::Is)
    }

    /// Its value, or `T`'s default when it is null or not there.
    fn unwrap_or_default(self) -> T
    where
        T: Default,
    {
        match self {
            InFull::Is(value) => value,
            InFull::Absent | InFull::Null => T::default(),
        }
    }
}

impl<T: Serialize> Serialize for InFull<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            InFull::Is(value) => value.serialize(serializer),
            InFull::Absent | InFull::Null => serializer.serialize_none(),
        }
    }
}

/// Null where it is, as an `Option` is.
impl<T: schemars::JsonSchema> schemars::JsonSchema for InFull<T> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        Option::<T>::schema_name()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        Option::<T>::json_schema(generator)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for InFull<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<InFull<T>, D::Error> {
        Option::deserialize(deserializer).map(InFull::or_null)
    }
}

impl From<ToolLine> for ToolFields {
    fn from(line: ToolLine) -> ToolFields {
        let (error, input, content, details, result) = match line.shown {
            ToolShown::Compact { error } => (
                error,
                InFull::Absent,
                InFull::Absent,
                InFull::Absent,
                InFull::Absent,
            ),
            ToolShown::Full {
                input,
                returned: None,
            } => (
                None,
                InFull::Is(input),
                InFull::Null,
                InFull::Null,
                InFull::Null,
            ),
            ToolShown::Full {
                input,
                returned: Some(returned),
            } => (
                Some(returned.error),
                InFull::Is(input),
                InFull::or_null(returned.content().map(<[Value]>::to_vec)),
                InFull::or_null(returned.details().cloned()),
                InFull::Is(returned.text),
            ),
        };
        ToolFields {
            tool_use_id: line.tool_use_id,
            tool: line.tool,
            argument: line.argument,
            account: line.account,
            error,
            input,
            result,
            content,
            details,
        }
    }
}

impl TryFrom<ToolFields> for ToolLine {
    type Error = &'static str;

    fn try_from(fields: ToolFields) -> Result<ToolLine, &'static str> {
        use InFull::{Absent, Is, Null};
        let shown = match (
            fields.error,
            fields.input,
            fields.result,
            fields.content,
            fields.details,
        ) {
            (error, Absent, Absent, Absent, Absent) => ToolShown::Compact { error },
            (None, called @ (Is(_) | Null), Null, Null, Null) => ToolShown::Full {
                input: called.unwrap_or_default(),
                returned: None,
            },
            (
                Some(error),
                called @ (Is(_) | Null),
                Is(result),
                content @ (Is(_) | Null),
                details @ (Is(_) | Null),
            ) => ToolShown::Full {
                input: called.unwrap_or_default(),
                returned: Some(CallResult {
                    error,
                    text: result,
                    other: content.unwrap_or_default(),
                    details: details.unwrap_or_default(),
                }),
            },
            _ => {
                return Err(
                    "a tool line in full must have an input, a result, content and details, \
                     null until the call returns and only then with an error",
                );
            }
        };
        Ok(ToolLine {
            tool_use_id: fields.tool_use_id,
            tool: fields.tool,
            argument: fields.argument,
            account: fields.account,
            shown,
        })
    }
}

/// The entries of `transcript` as Run shows them, in order, each with its
/// ID, by the names `logs --json` gives their facts. An entry's ID names
/// its place in its session, so it stays its own as the transcript grows.
pub fn entries(transcript: &Transcript, verbosity: Verbosity) -> Vec<(String, Stamped)> {
    keyed_lines(transcript, verbosity, Reader::Run)
        .into_iter()
        .filter_map(|(id, line)| match line {
            Line::Header(_) => None,
            Line::Entry(stamped) => Some((id, *stamped)),
        })
        .collect()
}

/// Whether `transcript` shows its `n`th session, from 1: each but the
/// session that the stage of a run in flight works in, while nothing of it
/// has been read.
pub fn shows_session(transcript: &Transcript, n: usize) -> bool {
    let Some(session) = transcript.sessions.get(n - 1) else {
        return false;
    };
    let current = transcript
        .in_flight
        .as_ref()
        .is_some_and(|in_flight| in_flight.working == Some(n));
    let nothing_read = session.start.is_none()
        && session.clone.is_none()
        && session.maintenance.is_none()
        && session.turns.is_empty();
    !(current && nothing_read)
}

fn lines(transcript: &Transcript, verbosity: Verbosity) -> Vec<Line> {
    keyed_lines(transcript, verbosity, Reader::Logs)
        .into_iter()
        .map(|(_, line)| line)
        .collect()
}

/// The lines of `transcript` as `reader` shows them, each with its ID.
fn keyed_lines(
    transcript: &Transcript,
    verbosity: Verbosity,
    reader: Reader,
) -> Vec<(String, Line)> {
    let mut lines = vec![(
        "run".to_string(),
        Line::Header(Header::Run {
            run: transcript.run,
            sessions: transcript.sessions.len(),
        }),
    )];
    for (i, session) in transcript.sessions.iter().enumerate() {
        if !shows_session(transcript, i + 1) {
            continue;
        }
        let id = (i + 1).to_string();
        let mut stamper = Stamper::new(i + 1, session.started_at);
        lines.push((id.clone(), stamper.header()));
        if let Some(start) = &session.start {
            lines.push((format!("{id}/start"), stamper.start(start, start.at)));
        }
        if let Some(clone) = &session.clone {
            lines.push((format!("{id}/clone"), stamper.clone_line(clone, clone.at)));
        }
        if let Some(maintenance) = &session.maintenance {
            lines.push((
                format!("{id}/maintenance"),
                stamper.maintenance(maintenance, maintenance.at),
            ));
        }
        for (n, turn) in session.turns.iter().enumerate() {
            let turn_id = format!("{id}/{}", n + 1);
            if let Some(what) = prompt_line(turn, n == 0, verbosity, reader) {
                lines.push((
                    turn_id.clone(),
                    stamper.line(Some(turn.started_at), Under::Session, what),
                ));
            }
            entry_lines(
                &turn.entries,
                (
                    &turn_id,
                    &mut EntryAt {
                        turn: n,
                        path: vec![],
                    },
                ),
                &Under::Session,
                session,
                (verbosity, reader),
                &mut stamper,
                &mut lines,
            );
            lines.extend(
                worked_for_line(session, n, &mut stamper)
                    .map(|line| (format!("{turn_id}/worked-for"), line)),
            );
            wait_lines(session, &WaitPlace::AfterTurn(n), &mut stamper, &mut lines);
        }
    }
    lines
}

/// The lines of `entries`, the entries at `place` in their turn, whose IDs
/// start with `parent`.
fn entry_lines(
    entries: &[Entry],
    (parent, place): (&str, &mut EntryAt),
    under: &Under,
    session: &Session,
    (verbosity, reader): (Verbosity, Reader),
    stamper: &mut Stamper,
    lines: &mut Vec<(String, Line)>,
) {
    for (i, entry) in entries.iter().enumerate() {
        let id = format!("{parent}/{}", i + 1);
        place.path.push(i);
        wait_lines(session, &WaitPlace::Before(place.clone()), stamper, lines);
        if let Some(what) = entry_line(entry, session, verbosity, reader) {
            lines.push((
                id.clone(),
                stamper.line(shown_at(entry), under.clone(), what),
            ));
        }
        if let What::Tool(call) = &entry.what {
            let sub_agent = under.sub_agent(&call.id);
            entry_lines(
                &call.entries,
                (&id, place),
                &sub_agent,
                session,
                (verbosity, reader),
                stamper,
                lines,
            );
        }
        place.path.pop();
    }
}

/// The lines of the waits of `session` at `place` that have ended, each
/// with its ID.
fn wait_lines(
    session: &Session,
    place: &WaitPlace,
    stamper: &mut Stamper,
    lines: &mut Vec<(String, Line)>,
) {
    for (k, wait) in session.waits.iter().enumerate() {
        if wait.end != End::Going && wait.place == *place {
            lines.push((
                format!("{}/wait-{}", stamper.number, k + 1),
                stamper.wait(session, wait),
            ));
        }
    }
}

struct Stamper {
    number: usize,
    clock: Clock,
    /// Its session's waits shown so far, as a followed transcript shows
    /// them.
    waits: WaitsShown,
}

impl Stamper {
    fn new(number: usize, started_at: Option<Timestamp>) -> Stamper {
        Stamper {
            number,
            clock: Clock::new(started_at),
            waits: WaitsShown::default(),
        }
    }

    /// The line of `wait`, a wait of `session`'s, as it shows at its place.
    fn wait(&mut self, session: &Session, wait: &Wait) -> Line {
        let under = match &wait.place {
            WaitPlace::Before(at) => under(session, at),
            WaitPlace::InTurn(_) | WaitPlace::AfterTurn(_) => Under::Session,
        };
        let duration_seconds = wait.seconds();
        self.line(Some(wait.at), under, EntryLine::Waited { duration_seconds })
    }

    /// The lines of the waits `waits` of `session`, by their number from 0.
    fn waits(&mut self, session: &Session, waits: Vec<usize>) -> Vec<Line> {
        waits
            .into_iter()
            .map(|k| self.wait(session, &session.waits[k]))
            .collect()
    }

    /// That the session started at `at`, unless when is already known.
    fn started(&mut self, at: Option<Timestamp>) {
        self.clock.started(at);
    }

    fn header(&self) -> Line {
        Line::Header(Header::Session {
            session: self.number,
            started_at: self.clock.started_at(),
        })
    }

    fn line(&mut self, at: Option<Timestamp>, under: Under, what: EntryLine) -> Line {
        let at = self.clock.tick(at);
        self.stamped(at, under, what)
    }

    fn stamped(&self, at: Option<Timestamp>, under: Under, what: EntryLine) -> Line {
        let stamp = Stamp {
            session: self.number,
            at,
            elapsed_seconds: self.clock.since_started(at),
            under,
        };
        Line::Entry(Box::new(Stamped { stamp, what }))
    }

    /// The line of where its session started from, `start`, as stated
    /// `at`.
    fn start(&mut self, start: &SessionStart, at: Timestamp) -> Line {
        let what = EntryLine::SessionStart(start.from.clone());
        self.line(Some(at), Under::Session, what)
    }

    /// The line of the making of `clone` at `at`.
    fn clone_line(&mut self, clone: &SessionClone, at: Timestamp) -> Line {
        let what = EntryLine::Clone(CloneLine {
            course: clone.course.clone(),
        });
        self.line(Some(at), Under::Session, what)
    }

    /// The line of `maintenance` at `at`.
    fn maintenance(&mut self, maintenance: &Maintenance, at: Timestamp) -> Line {
        let what = EntryLine::Maintenance(SessionMaintenanceLine {
            command: maintenance.command.clone(),
            course: maintenance.course.clone(),
        });
        self.line(Some(at), Under::Session, what)
    }
}

/// The line of the prompt that started `turn`, its session's `first` or
/// a later one, as `reader` shows it: `logs` shows a session's first prompt
/// only in full.
fn prompt_line(
    turn: &Turn,
    first: bool,
    verbosity: Verbosity,
    reader: Reader,
) -> Option<EntryLine> {
    let full = verbosity == Verbosity::Full;
    match &turn.prompt {
        Prompt::Stage { text: None, .. } => None,
        Prompt::Stage { .. } if first && reader == Reader::Logs && !full => None,
        Prompt::Stage {
            stage,
            text: Some(text),
        } => Some(EntryLine::Prompt {
            stage: stage.clone(),
            summary: (!(first && reader == Reader::Logs))
                .then(|| said::first_line(text).to_string()),
            text: full.then(|| text.clone()),
        }),
        Prompt::FollowUp(prompt) => Some(EntryLine::FollowUp {
            summary: prompt
                .as_deref()
                .map_or(String::new(), |text| said::first_line(text).to_string()),
            text: prompt.clone().filter(|_| full),
        }),
    }
}

/// The line that ends the `turn`th turn, from 0, of `session`, once it has
/// ended.
fn worked_for_line(session: &Session, turn: usize, stamper: &mut Stamper) -> Option<Line> {
    let span = Span::of(session.worked_for(turn)?)?;
    let at = session.turn_ended_at(turn);
    Some(stamper.line(at, Under::Session, EntryLine::WorkedFor(span)))
}

/// When `entry` happened as its line shows it: a thought once it ended,
/// where that is known.
fn shown_at(entry: &Entry) -> Option<Timestamp> {
    match &entry.what {
        What::Thought(thought) => thought.ended_at().or(entry.at),
        What::Message(_) | What::Context(_) | What::Tool(_) | What::Event(_) | What::Other(_) => {
            entry.at
        }
    }
}

fn entry_line(
    entry: &Entry,
    session: &Session,
    verbosity: Verbosity,
    reader: Reader,
) -> Option<EntryLine> {
    let full = verbosity == Verbosity::Full;
    let told = full && reader == Reader::Logs;
    Some(match &entry.what {
        What::Message(text) => EntryLine::Message { text: text.clone() },
        What::Thought(thought) => EntryLine::Thought(ThoughtLine {
            span: Span::of(session.thought_lasted(thought, entry.at))?,
            in_full: match &thought.held {
                _ if !full => None,
                Held::Text(text) if text.trim().is_empty() => None,
                Held::Text(text) => Some(ThoughtInFull::Text(text.clone())),
                Held::Redacted(block) => Some(ThoughtInFull::Other(block.clone())),
            },
        }),
        What::Context(text) if told => EntryLine::Context { text: text.clone() },
        What::Event(event) if told => EntryLine::Event {
            event: event.clone(),
        },
        What::Other(other) if told => EntryLine::Other {
            other: other.clone(),
        },
        What::Context(_) | What::Event(_) | What::Other(_) => return None,
        What::Tool(call) => EntryLine::Tool(ToolLine {
            tool_use_id: call.id.clone(),
            tool: call.tool.clone(),
            argument: call.shown_argument(session.dir.as_deref()),
            account: said::call_account(&call.account(), Reader::Logs).to_string(),
            shown: if full {
                ToolShown::Full {
                    input: call.input.clone(),
                    returned: call.result.clone(),
                }
            } else {
                ToolShown::Compact {
                    error: call.result.as_ref().map(|result| result.error),
                }
            },
        }),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct FollowedLine {
    /// What has been given of the transcript once it is: following goes on
    /// after it.
    pub given: Upto,
    pub line: Line,
}

/// A run's transcript followed as lines. The lines shown only ever grow.
pub struct Follower {
    run: RunId,
    verbosity: Verbosity,
    feed: Feed,
    numbering: Numbering,
    /// Each opened session's, by its number.
    stampers: HashMap<usize, Stamper>,
}

impl Follower {
    /// Following `run`'s transcript after what `after` says was given.
    pub fn new(run: RunId, verbosity: Verbosity, after: Upto) -> Follower {
        Follower {
            run,
            verbosity,
            feed: Feed::default(),
            numbering: Numbering::new(after),
            stampers: HashMap::new(),
        }
    }

    /// The next lines of `sessions`, the run's sessions' records, as `live`
    /// says how much of each has been written ([`Feed::read`]).
    pub fn read(&mut self, sessions: &[SessionRecord], live: Live) -> Vec<FollowedLine> {
        let mut layout = LineLayout {
            run: &self.run,
            verbosity: self.verbosity,
            numbering: &mut self.numbering,
            stampers: &mut self.stampers,
            lines: vec![],
        };
        self.feed.read(sessions, live, &mut layout);
        layout.lines
    }
}

/// The lines a [`Follower`] makes of one read.
struct LineLayout<'a> {
    run: &'a RunId,
    verbosity: Verbosity,
    numbering: &'a mut Numbering,
    stampers: &'a mut HashMap<usize, Stamper>,
    lines: Vec<FollowedLine>,
}

impl LineLayout<'_> {
    fn made(&mut self, read: ReadTo, line: Line) {
        if let Some(given) = self.numbering.next(read) {
            self.lines.push(FollowedLine { given, line });
        }
    }
}

impl Layout for LineLayout<'_> {
    fn began(&mut self, sessions: usize) {
        let header = Header::Run {
            run: *self.run,
            sessions,
        };
        self.made(START, Line::Header(header));
    }

    fn changed(&mut self, Changed { read, change }: Changed, session: &Session) {
        let stamper = self
            .stampers
            .entry(read.session)
            .or_insert_with(|| Stamper::new(read.session, session.started_at));
        stamper.started(session.started_at);
        let before = stamper.waits.before(&change, session);
        let mut lines = stamper.waits(session, before);
        let after_change = change.clone();
        lines.extend(changed_line(change, session, self.verbosity, stamper));
        let after = stamper.waits.after(&after_change, session);
        lines.extend(stamper.waits(session, after));
        for line in lines {
            self.made(read, line);
        }
    }
}

/// The line `change` makes of `session`, if any.
fn changed_line(
    change: Change,
    session: &Session,
    verbosity: Verbosity,
    stamper: &mut Stamper,
) -> Option<Line> {
    stamper.started(session.started_at);
    let (place, ended_at) = match change {
        Change::Opened => return Some(stamper.header()),
        Change::Turn(turn) => {
            let first = turn == 0;
            let turn = &session.turns[turn];
            let what = prompt_line(turn, first, verbosity, Reader::Logs)?;
            return Some(stamper.line(Some(turn.started_at), Under::Session, what));
        }
        Change::TurnEnded(turn) => return worked_for_line(session, turn, stamper),
        Change::Started => {
            let start = session
                .start
                .as_ref()
                .expect("a started session has a start");
            return Some(stamper.start(start, start.at));
        }
        Change::StartRestated(at) => {
            let start = session
                .start
                .as_ref()
                .expect("a started session has a start");
            return Some(stamper.start(start, at));
        }
        Change::Added(place) => (place, None),
        Change::Ended(place, ended_at) => (place, Some(ended_at)),
        Change::WaitBegan(_)
        | Change::WaitRestated(_)
        | Change::WaitEnded(_)
        | Change::SessionEnded => return None,
    };
    let at = match place {
        Place::Clone => {
            let clone = session.clone.as_ref().expect("a changed clone is there");
            return Some(stamper.clone_line(clone, ended_at.flatten().unwrap_or(clone.at)));
        }
        Place::Maintenance => {
            let maintenance = session
                .maintenance
                .as_ref()
                .expect("a changed maintenance command is there");
            return Some(
                stamper.maintenance(maintenance, ended_at.flatten().unwrap_or(maintenance.at)),
            );
        }
        Place::Entry(at) => at,
    };
    let entry = session.entry(&at);
    let what = entry_line(entry, session, verbosity, Reader::Logs)?;
    Some(stamper.line(
        ended_at.unwrap_or(shown_at(entry)),
        under(session, &at),
        what,
    ))
}

/// What the entry `at` is under: its session, or the calls that started the
/// sub-agents whose work it is.
fn under(session: &Session, at: &EntryAt) -> Under {
    let Some(parent) = at.parent() else {
        return Under::Session;
    };
    let What::Tool(call) = &session.entry(&parent).what else {
        unreachable!("an entry is under calls only")
    };
    under(session, &parent).sub_agent(&call.id)
}

pub fn render(transcript: &Transcript, verbosity: Verbosity, colour: bool) -> String {
    lines(transcript, verbosity)
        .iter()
        .map(|line| render_line(line, verbosity, colour))
        .collect()
}

/// `line` as text, coloured if `colour`, ending in a newline. `verbosity`
/// is that of the transcript `line` is of.
pub fn render_line(line: &Line, verbosity: Verbosity, colour: bool) -> String {
    let paint = Paint(colour);
    let mut shown = String::new();
    let Stamped { stamp, what } = match line {
        Line::Header(header) => {
            let heading = match header {
                Header::Run { run, sessions } => said::run_heading(*run, *sessions == 0),
                Header::Session {
                    session,
                    started_at,
                } => said::session_heading(*session, *started_at),
            };
            let _ = writeln!(shown, "{heading}");
            return shown;
        }
        Line::Entry(stamped) => &**stamped,
    };
    let time = stamp.elapsed_seconds.map_or(String::new(), elapsed);
    let indent = "  ".repeat(stamp.under.depth());
    let says = |written: Written| said_text(&written.said(Reader::Logs), paint);
    let (first, rest): (String, Vec<String>) = match what {
        EntryLine::Message { text } => block("", text),
        EntryLine::Thought(ThoughtLine { span, in_full }) => (
            paint.yellow(says(Written::Thought(*span))),
            match in_full {
                None => vec![],
                Some(ThoughtInFull::Text(text)) => indented("", text),
                Some(ThoughtInFull::Other(other)) => {
                    vec![format!("  {}{other}", Label::Other.text())]
                }
            },
        ),
        EntryLine::WorkedFor(span) => (says(Written::WorkedFor(*span)), vec![]),
        EntryLine::Waited { duration_seconds } => (
            says(Written::Waited {
                seconds: duration_seconds.map(whole_seconds),
            }),
            vec![],
        ),
        EntryLine::Context { text } => block(Label::Context.text(), text),
        EntryLine::Event { event } => (format!("{}{event}", Label::Event.text()), vec![]),
        EntryLine::Other { other } => (format!("{}{other}", Label::Other.text()), vec![]),
        EntryLine::Prompt {
            stage,
            text: Some(text),
            ..
        } => {
            let stage = stage.as_deref();
            (
                says(Written::Prompt {
                    stage,
                    text: said::first_line(text),
                }),
                after_first_line(text),
            )
        }
        EntryLine::Prompt { stage, summary, .. } => (
            says(Written::Prompt {
                stage: stage.as_deref(),
                text: summary.as_deref().unwrap_or_default(),
            }),
            vec![],
        ),
        EntryLine::FollowUp {
            text: Some(text), ..
        } => (
            says(Written::FollowUp {
                text: said::first_line(text),
            }),
            after_first_line(text),
        ),
        EntryLine::FollowUp { summary, .. } => (says(Written::FollowUp { text: summary }), vec![]),
        EntryLine::Tool(call) => (
            says(Written::Call {
                tool: &call.tool,
                argument: &call.argument,
                account: call.course(),
            }),
            call.shown
                .parts()
                .into_iter()
                .flat_map(|(label, text)| indented(label.text(), &text))
                .collect(),
        ),
        EntryLine::SessionStart(from) => (says(Written::SessionStart(from)), vec![]),
        EntryLine::Clone(CloneLine { course }) => (
            says(Written::Clone(course.as_ref())),
            course
                .ended()
                .and_then(|ended| ended.error.as_deref())
                .map_or(vec![], |error| {
                    let red: Vec<String> = error.lines().map(|part| paint.red(part)).collect();
                    indented("", &red.join("\n"))
                }),
        ),
        EntryLine::Maintenance(SessionMaintenanceLine { command, course }) => (
            says(Written::Maintenance {
                command,
                course: course.as_ref(),
            }),
            course.ended().map_or(vec![], |ended| {
                if ended.output_shown(verbosity == Verbosity::Full)
                    && !ended.output.trim().is_empty()
                {
                    indented("", &ended.output)
                } else {
                    vec![]
                }
            }),
        ),
    };
    let _ = writeln!(shown, "{time:>5}  {indent}{first}");
    for more in rest {
        if more.trim().is_empty() {
            shown.push('\n');
        } else {
            let _ = writeln!(shown, "       {indent}{more}");
        }
    }
    shown
}

/// `said` as a line of text, its tool in bold and an account that says
/// the entry failed in red, if `paint` colours.
fn said_text(said: &Said, paint: Paint) -> String {
    let head = match &said.head {
        Head::Words(words) => words.to_string(),
        Head::Call { tool, argument } => format!("{}({argument})", paint.bold(tool)),
    };
    let account = match &said.account {
        None => return head,
        Some(Course::Running) => RUNNING.to_string(),
        Some(Course::Interrupted) => INTERRUPTED.to_string(),
        Some(Course::Ended(Accounted { said, failed: true })) => paint.red(said),
        Some(Course::Ended(Accounted {
            said,
            failed: false,
        })) => said.to_string(),
    };
    format!("{head} → {account}")
}

fn indented(label: &str, text: &str) -> Vec<String> {
    let (first, rest) = block(label, text);
    std::iter::once(first)
        .chain(rest)
        .map(|line| format!("  {line}"))
        .collect()
}

/// The lines of a prompt after its first line, which its line shows.
fn after_first_line(text: &str) -> Vec<String> {
    block("", text.trim_start()).1
}

fn block(label: &str, text: &str) -> (String, Vec<String>) {
    let mut lines = text.trim_end().lines();
    let first = format!("{label}{}", lines.next().unwrap_or_default());
    (first, lines.map(str::to_string).collect())
}

/// The time since a session started, as an entry's line starts with it.
pub(crate) fn elapsed(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn json_lines(transcript: &Transcript, verbosity: Verbosity) -> String {
    lines(transcript, verbosity)
        .iter()
        .filter_map(json_line)
        .collect()
}

/// `line` as `logs --json` gives it, ending in a newline: its entry's
/// object, the same whichever harness ran the session, with none of a
/// turn's "worked for" line, and of a thought only its text, in full, where
/// its record holds any.
pub fn json_line(line: &Line) -> Option<String> {
    let json = match line {
        Line::Entry(stamped) => match &stamped.what {
            EntryLine::Thought(ThoughtLine {
                in_full: Some(ThoughtInFull::Text(text)),
                ..
            }) => serde_json::to_string(&Thinking {
                stamp: &stamped.stamp,
                text,
            }),
            EntryLine::Thought(ThoughtLine {
                in_full: Some(ThoughtInFull::Other(other)),
                ..
            }) => serde_json::to_string(&Line::Entry(Box::new(Stamped {
                stamp: stamped.stamp.clone(),
                what: EntryLine::Other {
                    other: other.clone(),
                },
            }))),
            EntryLine::Thought(_) | EntryLine::WorkedFor(_) | EntryLine::Waited { .. } => {
                return None;
            }
            EntryLine::Prompt { .. }
            | EntryLine::FollowUp { .. }
            | EntryLine::Message { .. }
            | EntryLine::Context { .. }
            | EntryLine::Event { .. }
            | EntryLine::Other { .. }
            | EntryLine::Tool(_)
            | EntryLine::SessionStart(_)
            | EntryLine::Clone(_)
            | EntryLine::Maintenance(_) => serde_json::to_string(line),
        },
        Line::Header(_) => serde_json::to_string(line),
    };
    Some(json.expect("the lines serialize") + "\n")
}

/// `line` whole as JSON, as the API's events carry it for the CLI to show as
/// text or as JSON.
pub fn wire_line(line: &Line) -> String {
    serde_json::to_string(line).expect("the lines serialize")
}

/// A thought as the agent's own JSON output gives it.
#[derive(Serialize)]
#[serde(tag = "type", rename = "thinking")]
struct Thinking<'a> {
    #[serde(flatten)]
    stamp: &'a Stamp,
    text: &'a str,
}
