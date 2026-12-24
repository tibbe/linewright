//! The lines `codex app-server` sends, turned into transcript records:
//! <https://developers.openai.com/codex/app-server#events>. A call is
//! recorded as its item starts, or else as it completes, and returns as it
//! completes. A sub-agent's work comes in a thread of its own, which the
//! call that spawned it starts; that call returns once each sub-agent it
//! spawned has ended.

use std::collections::{HashMap, HashSet, VecDeque};

use linewright_core::domain::Timestamp;
use linewright_core::transcript::{self, Held, Outcome, Record, Thread};
use serde::Deserialize as _;
use serde_json::Value;

use crate::protocol::{
    CollabAgentStatus, CollabStatus, CollabTool, CollabToolCall, CommandExecution, DynamicToolCall,
    Emitted, ExecutionStatus, FileChange, FileUpdateChange, Item, ItemCompleted, ItemStarted,
    McpToolCall, PatchChangeType, Reasoning, ThreadOpened, ThreadStartedNotification, ToolStatus,
    TurnCompleted, TurnStartedNotification, TurnStatus, WebSearch, method, name_of,
};

/// The translator of a session's lines.
#[derive(Default)]
pub struct Translator {
    /// The session's own thread, once it has opened or its first turn has
    /// started.
    main: Option<String>,
    /// Each sub-agent's thread, by its ID.
    sub_agents: HashMap<String, SubAgent>,
    /// Each spawn recorded, by its call's ID.
    spawns: HashMap<String, Spawned>,
    /// The spawns of each thread under way whose sub-agent's thread is not
    /// yet known, in the order they started.
    spawning: HashMap<String, VecDeque<Spawn>>,
    /// The calls recorded.
    called: HashSet<String>,
}

/// A sub-agent's thread.
struct SubAgent {
    /// The call whose work its work is: the spawn of it, or else the first
    /// call that worked with it.
    call: String,
    /// Its last message.
    said: Option<String>,
    /// How it ended, once it has: `Err` with why where it failed.
    ended: Option<Result<(), String>>,
}

/// A spawn recorded.
#[derive(Default)]
struct Spawned {
    /// How many tools its sub-agents have called.
    tool_uses: u64,
    /// The threads of the sub-agents it spawned, once it has completed.
    threads: Option<Vec<String>>,
}

/// A spawn of a sub-agent under way, not yet recorded.
struct Spawn {
    at: Option<Timestamp>,
    call: String,
    prompt: String,
    input: Value,
}

/// A call an item makes.
struct Called {
    id: String,
    tool: String,
    argument: String,
}

/// The time `millis`, in milliseconds since the Unix epoch, says.
fn time(millis: Option<i64>) -> Option<Timestamp> {
    millis.and_then(Timestamp::from_timestamp_millis)
}

impl transcript::Translator for Translator {
    fn line(&mut self, native: &str) -> Vec<Record> {
        let Ok(message) = serde_json::from_str::<Value>(native) else {
            return vec![];
        };
        let emitted = Emitted::deserialize(&message)
            .ok()
            .and_then(|emitted| time(emitted.emitted_at_ms));
        let params = &message["params"];
        match message["method"].as_str() {
            None => self.answer(&message["result"]),
            Some(method::THREAD_STARTED) => ThreadStartedNotification::deserialize(params)
                .map_or(vec![], |started| self.thread_started(started)),
            Some(method::TURN_STARTED) => {
                if self.main.is_none()
                    && let Ok(started) = TurnStartedNotification::deserialize(params)
                {
                    self.main = Some(started.thread_id);
                }
                vec![]
            }
            Some(method::TURN_COMPLETED) => TurnCompleted::deserialize(params)
                .map_or(vec![], |completed| self.turn_completed(emitted, &completed)),
            Some(method::ITEM_STARTED) => ItemStarted::deserialize(params)
                .map_or(vec![], |started| self.item_started(&started)),
            Some(method::ITEM_COMPLETED) => ItemCompleted::deserialize(params)
                .map_or(vec![], |completed| {
                    self.item_completed(&completed, &message)
                }),
            Some(_) => vec![],
        }
    }
}

impl Translator {
    /// The records of an answer to a request: where it opens a thread in a
    /// directory, that the agent began its work there.
    fn answer(&mut self, result: &Value) -> Vec<Record> {
        let Ok(opened) = ThreadOpened::deserialize(result) else {
            return vec![];
        };
        self.main.get_or_insert(opened.thread.id);
        opened
            .cwd
            .map(|dir| Record::Began {
                at: None,
                dir: Some(dir),
            })
            .into_iter()
            .collect()
    }

    /// The thread of `thread`'s records: a sub-agent's where a call worked
    /// with it, and `None` where it is neither that nor the session's own.
    fn thread(&self, thread: &str) -> Option<Thread> {
        if self.main.as_deref().is_none_or(|main| main == thread) {
            return Some(Thread::Main);
        }
        self.sub_agents
            .get(thread)
            .map(|sub_agent| Thread::SubAgent {
                call: sub_agent.call.clone(),
            })
    }

    /// The records of `calls`, all of one item, in `thread`, each unless it
    /// is recorded already, the item counted as a tool use of the spawn
    /// whose sub-agent's thread it is in where none of them was.
    fn record_calls(
        &mut self,
        at: Option<Timestamp>,
        thread: &Thread,
        calls: Vec<Called>,
        input: &Value,
    ) -> Vec<Record> {
        let first = calls.iter().all(|call| !self.called.contains(&call.id));
        if first
            && !calls.is_empty()
            && let Thread::SubAgent { call } = thread
            && let Some(spawn) = self.spawns.get_mut(call)
        {
            spawn.tool_uses += 1;
        }
        calls
            .into_iter()
            .filter(|call| self.called.insert(call.id.clone()))
            .map(|call| Record::Call {
                at,
                thread: thread.clone(),
                id: call.id,
                tool: call.tool,
                argument: call.argument,
                input: input.clone(),
            })
            .collect()
    }

    /// The record of the spawn `call`, unless it is recorded already.
    fn record_spawn(
        &mut self,
        at: Option<Timestamp>,
        thread: &Thread,
        call: &str,
        argument: &str,
        input: &Value,
    ) -> Vec<Record> {
        self.spawns.entry(call.to_string()).or_default();
        let called = Called {
            id: call.to_string(),
            tool: name_of(&CollabTool::SpawnAgent),
            argument: argument.to_string(),
        };
        self.record_calls(at, thread, vec![called], input)
    }

    fn item_started(&mut self, started: &ItemStarted) -> Vec<Record> {
        let Some(thread) = self.thread(&started.thread_id) else {
            return vec![];
        };
        let at = time(started.started_at_ms);
        let input = &started.item;
        match Item::of(input) {
            Item::Reasoning(_) => vec![Record::Thinking { at, thread }],
            Item::CollabToolCall(call)
                if call.tool == CollabTool::SpawnAgent && call.receiver_thread_ids.is_empty() =>
            {
                self.spawning
                    .entry(call.sender_thread_id.clone())
                    .or_default()
                    .push_back(Spawn {
                        at,
                        call: call.id,
                        prompt: call.prompt.unwrap_or_default(),
                        input: input.clone(),
                    });
                vec![]
            }
            Item::CollabToolCall(call) => self.collab_called(at, &thread, &call, input),
            Item::WebSearch(search) if search_argument(&search).is_empty() => vec![],
            item @ (Item::AgentMessage(_)
            | Item::UserMessage(_)
            | Item::CommandExecution(_)
            | Item::FileChange(_)
            | Item::McpToolCall(_)
            | Item::DynamicToolCall(_)
            | Item::WebSearch(_)
            | Item::ImageView(_)
            | Item::ContextCompaction
            | Item::Other) => self.record_calls(at, &thread, calls(&item), input),
        }
    }

    fn item_completed(&mut self, completed: &ItemCompleted, message: &Value) -> Vec<Record> {
        let Some(thread) = self.thread(&completed.thread_id) else {
            return vec![];
        };
        let at = time(completed.completed_at_ms);
        let input = &completed.item;
        match Item::of(input) {
            Item::AgentMessage(said) => {
                if let Some(sub_agent) = self.sub_agents.get_mut(&completed.thread_id) {
                    sub_agent.said = Some(said.text.clone());
                }
                vec![Record::Message {
                    at,
                    thread,
                    text: said.text,
                }]
            }
            Item::UserMessage(told) => vec![Record::Context {
                at,
                thread,
                text: told.text(),
            }],
            Item::Reasoning(reasoning) => vec![Record::Thought {
                at,
                thread,
                held: Held::Text(thought(reasoning)),
            }],
            Item::ContextCompaction => vec![Record::Event {
                at,
                value: message.clone(),
            }],
            Item::Other => vec![Record::Other {
                at,
                thread,
                value: message.clone(),
            }],
            Item::CollabToolCall(call) if call.tool == CollabTool::SpawnAgent => {
                self.spawned(at, &thread, &call, input)
            }
            Item::CollabToolCall(call) => {
                let mut records = self.collab_called(at, &thread, &call, input);
                let outcome = collab_failed(&call).unwrap_or(Outcome::Said);
                records.push(returned(at, &call.id, call.said(), outcome));
                records.extend(self.states_told(at, &call));
                records
            }
            item @ (Item::CommandExecution(_)
            | Item::FileChange(_)
            | Item::McpToolCall(_)
            | Item::DynamicToolCall(_)
            | Item::WebSearch(_)
            | Item::ImageView(_)) => {
                let mut records = self.record_calls(at, &thread, calls(&item), input);
                records.extend(returns(at, item));
                records
            }
        }
    }

    /// The call of a tool that works with sub-agents, other than a spawn
    /// whose sub-agents' threads it does not yet name, whose threads' work
    /// is its work unless it is another's.
    fn collab_called(
        &mut self,
        at: Option<Timestamp>,
        thread: &Thread,
        call: &CollabToolCall,
        input: &Value,
    ) -> Vec<Record> {
        self.adopt(&call.id, &call.receiver_thread_ids);
        let prompt = call.prompt.clone().unwrap_or_default();
        if call.tool == CollabTool::SpawnAgent {
            return self.record_spawn(at, thread, &call.id, &prompt, input);
        }
        let called = Called {
            id: call.id.clone(),
            tool: name_of(&call.tool),
            argument: prompt,
        };
        self.record_calls(at, thread, vec![called], input)
    }

    /// That the work of the threads `threads` is the call `call`'s, but for
    /// any whose work is another's.
    fn adopt(&mut self, call: &str, threads: &[String]) {
        for thread in threads {
            self.sub_agents
                .entry(thread.clone())
                .or_insert_with(|| SubAgent {
                    call: call.to_string(),
                    said: None,
                    ended: None,
                });
        }
    }

    /// The records of a thread that has started: where it is a new
    /// sub-agent's, the call of the spawn under way in the thread that
    /// spawned it, of the sub-agent's role, if it has one.
    fn thread_started(&mut self, started: ThreadStartedNotification) -> Vec<Record> {
        let started = started.thread;
        if self.sub_agents.contains_key(&started.id) {
            return vec![];
        }
        let Some(parent) = started.parent_thread_id else {
            return vec![];
        };
        let Some(spawn) = self.spawning.get_mut(&parent).and_then(VecDeque::pop_front) else {
            return vec![];
        };
        self.adopt(&spawn.call, std::slice::from_ref(&started.id));
        let Some(thread) = self.thread(&parent) else {
            return vec![];
        };
        let argument = started.agent_role.unwrap_or(spawn.prompt);
        self.record_spawn(spawn.at, &thread, &spawn.call, &argument, &spawn.input)
    }

    /// The records of a spawn that has completed: its call, unless it is
    /// recorded, and its return where it failed or its sub-agents have
    /// ended already.
    fn spawned(
        &mut self,
        at: Option<Timestamp>,
        thread: &Thread,
        call: &CollabToolCall,
        input: &Value,
    ) -> Vec<Record> {
        if let Some(spawns) = self.spawning.get_mut(&call.sender_thread_id) {
            spawns.retain(|spawn| spawn.call != call.id);
        }
        let mut records = self.collab_called(at, thread, call, input);
        if let Some(failed) = collab_failed(call) {
            self.spawns.remove(&call.id);
            records.push(returned(at, &call.id, call.said(), failed));
            return records;
        }
        if let Some(spawn) = self.spawns.get_mut(&call.id) {
            spawn.threads = Some(call.receiver_thread_ids.clone());
        }
        records.extend(self.states_told(at, call));
        records.extend(self.finished(at, &call.id));
        records
    }

    /// The returns of the spawns whose sub-agents' last states `call`
    /// tells have them all ended.
    fn states_told(&mut self, at: Option<Timestamp>, call: &CollabToolCall) -> Vec<Record> {
        let mut records = vec![];
        for (thread, state) in &call.agents_states {
            let ended = match state.status {
                CollabAgentStatus::Completed | CollabAgentStatus::Shutdown => Ok(()),
                CollabAgentStatus::Interrupted
                | CollabAgentStatus::Errored
                | CollabAgentStatus::NotFound => Err(state
                    .message
                    .clone()
                    .unwrap_or_else(|| name_of(&state.status))),
                CollabAgentStatus::PendingInit
                | CollabAgentStatus::Running
                | CollabAgentStatus::Unknown => continue,
            };
            if let Some(sub_agent) = self.sub_agents.get_mut(thread)
                && sub_agent.said.is_none()
            {
                sub_agent.said.clone_from(&state.message);
            }
            records.extend(self.sub_agent_ended(at, thread, ended));
        }
        records
    }

    /// The records of a turn that has completed: where it is a sub-agent's,
    /// that the sub-agent has ended.
    fn turn_completed(&mut self, at: Option<Timestamp>, completed: &TurnCompleted) -> Vec<Record> {
        let turn = &completed.turn;
        let ended = match turn.status {
            TurnStatus::Completed => Ok(()),
            TurnStatus::Failed
            | TurnStatus::Interrupted
            | TurnStatus::InProgress
            | TurnStatus::Unknown => Err(turn
                .error
                .as_ref()
                .map_or_else(|| name_of(&turn.status), |error| error.message.clone())),
        };
        self.sub_agent_ended(at, &completed.thread_id, ended)
    }

    /// The records of the end of the sub-agent's thread `thread`, as
    /// `ended` says, if it is one and has not ended before: the return of
    /// the spawn of it, if its other sub-agents have ended too.
    fn sub_agent_ended(
        &mut self,
        at: Option<Timestamp>,
        thread: &str,
        ended: Result<(), String>,
    ) -> Vec<Record> {
        let Some(sub_agent) = self.sub_agents.get_mut(thread) else {
            return vec![];
        };
        if sub_agent.ended.is_some() {
            return vec![];
        }
        sub_agent.ended = Some(ended);
        let call = sub_agent.call.clone();
        self.finished(at, &call).into_iter().collect()
    }

    /// The return of the spawn `call` once it has completed and each
    /// sub-agent it spawned has ended: failed where any of them failed.
    fn finished(&mut self, at: Option<Timestamp>, call: &str) -> Option<Record> {
        let threads = self.spawns.get(call)?.threads.as_ref()?;
        let sub_agents: Vec<&SubAgent> = threads
            .iter()
            .map(|thread| self.sub_agents.get(thread))
            .collect::<Option<_>>()?;
        if sub_agents.iter().any(|sub_agent| sub_agent.ended.is_none()) {
            return None;
        }
        let text = sub_agents
            .iter()
            .filter_map(|sub_agent| sub_agent.said.clone())
            .collect::<Vec<_>>()
            .join("\n\n");
        let failed = sub_agents
            .iter()
            .find_map(|sub_agent| sub_agent.ended.clone()?.err());
        let spawn = self.spawns.remove(call)?;
        let outcome = match failed {
            Some(error) => Outcome::Failed { exit: None, error },
            None => Outcome::SubAgentDone {
                tool_uses: spawn.tool_uses,
                seconds: None,
            },
        };
        Some(returned(at, call, text, outcome))
    }
}

/// The calls `item` makes: a file change one of each path it changes, any
/// other tool's item one, named by its tool or else by its item's type, and
/// any other item none.
fn calls(item: &Item) -> Vec<Called> {
    let one = |id: &str, tool: &str, argument: &str| {
        vec![Called {
            id: id.to_string(),
            tool: tool.to_string(),
            argument: argument.to_string(),
        }]
    };
    match item {
        Item::CommandExecution(command) => one(&command.id, "commandExecution", &command.command),
        Item::FileChange(change) => change
            .changes
            .iter()
            .enumerate()
            .map(|(n, path)| Called {
                id: change_id(change, n),
                tool: "fileChange".into(),
                argument: path.path.clone(),
            })
            .collect(),
        Item::McpToolCall(call) => one(&call.id, &call.tool, first_text(&call.arguments)),
        Item::DynamicToolCall(call) => one(&call.id, &call.tool, first_text(&call.arguments)),
        Item::WebSearch(search) => one(&search.id, "webSearch", &search_argument(search)),
        Item::ImageView(view) => one(&view.id, "imageView", &view.path),
        Item::AgentMessage(_)
        | Item::UserMessage(_)
        | Item::CollabToolCall(_)
        | Item::Reasoning(_)
        | Item::ContextCompaction
        | Item::Other => vec![],
    }
}

/// The returns of the calls of `item`, which has completed.
fn returns(at: Option<Timestamp>, item: Item) -> Vec<Record> {
    match item {
        Item::CommandExecution(command) => vec![command_returned(at, command)],
        Item::FileChange(change) => change
            .changes
            .iter()
            .enumerate()
            .map(|(n, path)| change_returned(at, &change, n, path))
            .collect(),
        Item::McpToolCall(call) => vec![mcp_returned(at, call)],
        Item::DynamicToolCall(call) => vec![dynamic_returned(at, &call)],
        Item::WebSearch(search) => vec![returned(at, &search.id, String::new(), Outcome::Said)],
        Item::ImageView(view) => vec![returned(
            at,
            &view.id,
            String::new(),
            Outcome::Read { lines: 0 },
        )],
        Item::AgentMessage(_)
        | Item::UserMessage(_)
        | Item::CollabToolCall(_)
        | Item::Reasoning(_)
        | Item::ContextCompaction
        | Item::Other => vec![],
    }
}

/// The argument of a web search: its query, or else the pattern it
/// searches a page for, or the page it opens or searches.
fn search_argument(search: &WebSearch) -> String {
    if !search.query.is_empty() {
        return search.query.clone();
    }
    search
        .page()
        .and_then(|page| page.pattern.or(page.url))
        .unwrap_or_default()
}

/// The error of a failed call that says none of its own.
const NO_ERROR_GIVEN: &str = "no error given";

fn returned(at: Option<Timestamp>, id: &str, text: String, outcome: Outcome) -> Record {
    Record::Returned {
        at,
        id: id.to_string(),
        text,
        other: vec![],
        details: Value::Null,
        outcome,
    }
}

fn command_returned(at: Option<Timestamp>, command: CommandExecution) -> Record {
    let output = command.aggregated_output.unwrap_or_default();
    let outcome = match (command.status, command.exit_code) {
        (_, Some(code)) if code != 0 => Outcome::Failed {
            exit: Some(code),
            error: output.trim().to_string(),
        },
        (ExecutionStatus::Declined, _) => Outcome::Failed {
            exit: None,
            error: failure(&output, "declined"),
        },
        (ExecutionStatus::Failed, _) => Outcome::Failed {
            exit: None,
            error: failure(&output, NO_ERROR_GIVEN),
        },
        (
            ExecutionStatus::Completed | ExecutionStatus::InProgress | ExecutionStatus::Unknown,
            Some(_) | None,
        ) => Outcome::Exited {
            lines: output.lines().count(),
        },
    };
    returned(at, &command.id, output, outcome)
}

/// The ID of the call of the `n`th path a file change changes.
fn change_id(change: &FileChange, n: usize) -> String {
    format!("{}:{n}", change.id)
}

fn change_returned(
    at: Option<Timestamp>,
    change: &FileChange,
    n: usize,
    path: &FileUpdateChange,
) -> Record {
    let failed = |error: &str| Outcome::Failed {
        exit: None,
        error: error.to_string(),
    };
    let outcome = match (change.status, path.kind.r#type) {
        (ExecutionStatus::Declined, _) => failed("declined"),
        (ExecutionStatus::Failed, _) => failed("not applied"),
        (_, PatchChangeType::Add) => Outcome::Wrote {
            lines: path.diff.lines().count(),
        },
        (_, PatchChangeType::Update | PatchChangeType::Delete | PatchChangeType::Unknown) => {
            Outcome::Edited
        }
    };
    returned(at, &change_id(change, n), path.diff.clone(), outcome)
}

fn mcp_returned(at: Option<Timestamp>, call: McpToolCall) -> Record {
    let text = texts(call.result.iter().flat_map(|result| &result.content));
    let outcome = match (call.error, call.status) {
        (Some(error), _) => Outcome::Failed {
            exit: None,
            error: error.message,
        },
        (None, ToolStatus::Failed) => Outcome::Failed {
            exit: None,
            error: failure(&text, NO_ERROR_GIVEN),
        },
        (None, ToolStatus::Completed | ToolStatus::InProgress | ToolStatus::Unknown) => {
            Outcome::Said
        }
    };
    returned(at, &call.id, text, outcome)
}

fn dynamic_returned(at: Option<Timestamp>, call: &DynamicToolCall) -> Record {
    let text = texts(call.content_items.iter().flatten());
    let outcome = if call.success == Some(false) || call.status == ToolStatus::Failed {
        Outcome::Failed {
            exit: None,
            error: failure(&text, NO_ERROR_GIVEN),
        }
    } else {
        Outcome::Said
    };
    returned(at, &call.id, text, outcome)
}

/// The outcome of a call of a tool that works with sub-agents, where it
/// failed or was interrupted.
fn collab_failed(call: &CollabToolCall) -> Option<Outcome> {
    match call.status {
        CollabStatus::Failed | CollabStatus::Interrupted => Some(Outcome::Failed {
            exit: None,
            error: failure(&call.said(), &name_of(&call.status)),
        }),
        CollabStatus::InProgress | CollabStatus::Completed | CollabStatus::Unknown => None,
    }
}

/// The error a failed call says: `text`, trimmed, or else `otherwise`.
fn failure(text: &str, otherwise: &str) -> String {
    match text.trim() {
        "" => otherwise.to_string(),
        said => said.to_string(),
    }
}

/// The text of the text content of a tool's result, one after another.
fn texts<'a>(content: impl Iterator<Item = &'a Value>) -> String {
    content
        .filter(|part| matches!(part["type"].as_str(), Some("text" | "inputText")))
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The first text input of a tool's arguments, empty if there is none.
fn first_text(arguments: &Value) -> &str {
    arguments
        .as_object()
        .and_then(|arguments| arguments.values().find_map(Value::as_str))
        .unwrap_or_default()
}

/// A thought's text: its summary's sections, or else its own text.
fn thought(reasoning: Reasoning) -> String {
    let sections = if reasoning.summary.is_empty() {
        reasoning.content
    } else {
        reasoning.summary
    };
    sections.join("\n\n")
}
