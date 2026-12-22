//! Antigravity CLI's stream-json, as `agy --output-format stream-json`
//! writes it, turned into transcript records:
//! <https://antigravity.google/docs/cli/headless#streaming-json>. The
//! stream stamps no times, so records leave `at` for the harness to fill.

use std::collections::HashMap;

use linewright_core::transcript::{self, Outcome, Record, Thread};
use serde_json::Value;

/// The translator of a turn's stream, which knows the conversations and the
/// steps it has read.
#[derive(Default)]
pub struct Translator {
    /// The call that started each sub-agent's conversation.
    sub_agents: HashMap<String, String>,
    /// What each step has streamed, by its call's ID.
    steps: HashMap<String, Step>,
}

/// What a step has streamed so far.
#[derive(Default)]
struct Step {
    /// Its text, its `text_delta`s joined.
    text: String,
    /// Whether its call has been recorded.
    called: bool,
    /// Whether it has ended.
    ended: bool,
}

/// The kinds of Antigravity's tools whose calls' accounts are their tool
/// kind's, by the names its harness gives them:
/// <https://antigravity.google/docs/sdk/tools>,
/// <https://antigravity.google/docs/changelog>.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Command,
    Read,
    Write,
    Edit,
    Search,
    SubAgent,
    WebFetch,
    WebSearch,
}

impl Tool {
    fn named(name: &str) -> Option<Tool> {
        Some(match name {
            "run_command" => Tool::Command,
            "view_file" => Tool::Read,
            "create_file" | "write_to_file" => Tool::Write,
            "edit_file" | "replace_file_content" | "multi_replace_file_content" => Tool::Edit,
            "grep_search" | "find_by_name" | "search_directory" | "find_file" => Tool::Search,
            "invoke_subagent" | "start_subagent" => Tool::SubAgent,
            "read_url_content" => Tool::WebFetch,
            "search_web" => Tool::WebSearch,
            _ => return None,
        })
    }

    /// The parameter that holds its kind's argument: `run_command`'s
    /// `CommandLine`, as the documentation names it
    /// (<https://antigravity.google/docs/cli/headless#tool-calls-in-the-stream>),
    /// and for the others, which it leaves unnamed, the first text input
    /// whose name holds one of the words of what the argument is, such as a
    /// path's `Path` or `File`.
    fn argument(self, input: &Value) -> Option<&str> {
        let words: &[&str] = match self {
            Tool::Command => return input["CommandLine"].as_str(),
            Tool::Read | Tool::Write | Tool::Edit => &["path", "file"],
            Tool::Search => &["pattern", "query"],
            Tool::SubAgent => &["role", "description"],
            Tool::WebFetch => &["url"],
            Tool::WebSearch => &["query"],
        };
        input.as_object()?.iter().find_map(|(name, value)| {
            let name = name.to_lowercase();
            words
                .iter()
                .any(|word| name.contains(word))
                .then(|| value.as_str())
                .flatten()
        })
    }
}

impl transcript::Translator for Translator {
    fn line(&mut self, native: &str) -> Vec<Record> {
        match serde_json::from_str::<Value>(native) {
            Ok(event) => self.event(event),
            Err(_) => vec![],
        }
    }
}

impl Translator {
    fn event(&mut self, event: Value) -> Vec<Record> {
        match event["event"].as_str() {
            Some("init") => {
                vec![
                    Record::Began {
                        at: None,
                        dir: event["init"]["cwd"].as_str().map(str::to_string),
                    },
                    Record::Event {
                        at: None,
                        value: event,
                    },
                ]
            }
            Some("step_update") => self.step(&event),
            _ => vec![Record::Event {
                at: None,
                value: event,
            }],
        }
    }

    /// The thread of the conversation `conversation`: a sub-agent's where a
    /// call started it.
    fn thread(&self, conversation: Option<&str>) -> Thread {
        match conversation.and_then(|conversation| self.sub_agents.get(conversation)) {
            Some(call) => Thread::SubAgent { call: call.clone() },
            None => Thread::Main,
        }
    }

    fn step(&mut self, event: &Value) -> Vec<Record> {
        let update = &event["step_update"];
        let id = step_id(update);
        let thread = self.thread(update["conversation_id"].as_str());
        let ended = ended(update);
        for spawned in update["subagent_info"]["subagents"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(spawned) = spawned["conversation_id"].as_str() {
                self.sub_agents.insert(spawned.to_string(), id.clone());
            }
        }
        let tool = tool_name(update);
        let step = self.steps.entry(id.clone()).or_default();
        if step.ended {
            return vec![];
        }
        step.ended = ended;
        match update["step_type"].as_str() {
            Some("agent_response") => {
                step.text
                    .push_str(update["text_delta"].as_str().unwrap_or_default());
                if !ended || step.text.trim().is_empty() {
                    return vec![];
                }
                vec![Record::Message {
                    at: None,
                    thread,
                    text: step.text.clone(),
                }]
            }
            _ if let Some(name) = tool => {
                let mut records = vec![];
                let input = input_of(update);
                if !step.called && (ended || !input.is_null()) {
                    step.called = true;
                    records.push(Record::Call {
                        at: None,
                        thread,
                        id: id.clone(),
                        tool: name.clone(),
                        argument: argument(Tool::named(&name), &input),
                        input,
                    });
                }
                if ended {
                    records.push(self.returned(id, &name, update));
                }
                records
            }
            Some("user_input") => vec![],
            _ if ended => vec![Record::Event {
                at: None,
                value: event.clone(),
            }],
            _ => vec![],
        }
    }

    /// The return of the call `id` of the tool `name`, as its ended step
    /// `update` tells it.
    fn returned(&self, id: String, name: &str, update: &Value) -> Record {
        let info = &update["tool_info"];
        let text = match &info["output"] {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            other @ (Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => {
                other.to_string()
            }
        };
        let error = info["error"]["message"]
            .as_str()
            .map(str::to_string)
            .or_else(|| (update["state"] == "ERROR").then(|| text.clone()));
        let tool = Tool::named(name);
        let outcome = match (error, tool) {
            (Some(error), _) => Outcome::Failed { exit: None, error },
            (None, Some(Tool::Command)) => command_outcome(&text),
            (None, Some(Tool::Read)) => Outcome::Read {
                lines: text.lines().count(),
            },
            (None, Some(Tool::Write)) => {
                let input = input_of(update);
                Outcome::Wrote {
                    lines: written(&input, &argument(tool, &input)),
                }
            }
            (None, Some(Tool::Edit)) => Outcome::Edited,
            (None, Some(Tool::SubAgent)) => Outcome::SubAgentDone {
                tool_uses: self.tool_uses_under(&id),
                seconds: update["duration_seconds"]
                    .as_f64()
                    .map(transcript::whole_seconds),
            },
            (None, Some(Tool::Search | Tool::WebFetch | Tool::WebSearch) | None) => Outcome::Said,
        };
        let details = if update["subagent_info"].is_null() {
            info.clone()
        } else {
            update["subagent_info"].clone()
        };
        Record::Returned {
            at: None,
            id,
            text,
            other: vec![],
            details,
            outcome,
        }
    }

    /// How many tools the sub-agents that the call `call` started called.
    fn tool_uses_under(&self, call: &str) -> u64 {
        let conversations: Vec<&String> = self
            .sub_agents
            .iter()
            .filter(|(_, started_by)| *started_by == call)
            .map(|(conversation, _)| conversation)
            .collect();
        let calls = self
            .steps
            .iter()
            .filter(|(id, step)| {
                step.called
                    && conversations
                        .iter()
                        .any(|conversation| id.starts_with(&format!("{conversation}:")))
            })
            .count();
        u64::try_from(calls).unwrap_or(u64::MAX)
    }
}

/// The ID of the step `update` is of, and of its call: its conversation's
/// and its index.
pub(crate) fn step_id(update: &Value) -> String {
    format!(
        "{}:{}",
        update["conversation_id"].as_str().unwrap_or_default(),
        update["step_index"]
    )
}

/// Whether the step `update` is of has ended, done or failed.
pub(crate) fn ended(update: &Value) -> bool {
    matches!(update["state"].as_str(), Some("DONE" | "ERROR"))
}

/// The name of the tool `update` calls, if it is a tool step's: its
/// `tool_name`, or else its `tool_info`'s `name`.
fn tool_name(update: &Value) -> Option<String> {
    update["tool_name"]
        .as_str()
        .or_else(|| update["tool_info"]["name"].as_str())
        .map(str::to_string)
}

/// A call's input: its `tool_info`'s `parameters`, or else the
/// `subagent_info` of a step that spawns sub-agents.
fn input_of(update: &Value) -> Value {
    match &update["tool_info"]["parameters"] {
        Value::Null => update["subagent_info"].clone(),
        parameters @ (Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Array(_)
        | Value::Object(_)) => parameters.clone(),
    }
}

/// The argument of a call of `tool` with `input`: its kind's parameter, a
/// sub-agent's role, or else the first text input.
fn argument(tool: Option<Tool>, input: &Value) -> String {
    if tool == Some(Tool::SubAgent)
        && let Some(role) = input["subagents"][0]["role"]
            .as_str()
            .or_else(|| input["subagents"][0]["type_name"].as_str())
    {
        return role.to_string();
    }
    tool.and_then(|tool| tool.argument(input))
        .or_else(|| first_text(input))
        .unwrap_or_default()
        .to_string()
}

fn first_text(input: &Value) -> Option<&str> {
    input
        .as_object()
        .and_then(|input| input.values().find_map(Value::as_str))
}

/// How many lines a file write of `input`, whose argument is `argument`,
/// wrote: those of its longest other text input, which the documentation
/// leaves unnamed.
fn written(input: &Value, argument: &str) -> usize {
    input
        .as_object()
        .into_iter()
        .flat_map(|input| input.values())
        .filter_map(Value::as_str)
        .filter(|text| *text != argument)
        .max_by_key(|text| text.len())
        .map_or(0, |text| text.lines().count())
}

/// The prefix of the output of a command that exited with an error, as
/// Antigravity CLI writes it
/// (<https://github.com/brushtyler/devloop/issues/920>).
const EXITED_WITH: &str = "Command exited with code ";

/// How a command whose call returned `output` went.
fn command_outcome(output: &str) -> Outcome {
    let exit = output
        .lines()
        .next()
        .and_then(|line| line.trim().strip_prefix(EXITED_WITH))
        .and_then(|code| code.trim().parse::<i32>().ok());
    match exit {
        Some(code) if code != 0 => Outcome::Failed {
            exit: Some(code),
            error: output.trim().to_string(),
        },
        _ => Outcome::Exited {
            lines: output.lines().count(),
        },
    }
}
