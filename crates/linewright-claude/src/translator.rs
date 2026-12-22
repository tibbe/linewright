//! Claude Code's stream-json, as `claude -p --output-format stream-json
//! --verbose` writes it, turned into transcript records:
//! <https://code.claude.com/docs/en/agent-sdk/typescript#message-types>.

use std::collections::HashMap;

use linewright_core::domain::Timestamp;
use linewright_core::transcript::{self, Held, Outcome, Record, Thread};
use serde_json::Value;

/// The translator of a turn's stream, which knows each call it has read.
#[derive(Default)]
pub struct Translator {
    calls: HashMap<String, Called>,
}

/// A call the stream has made: its tool and its input.
struct Called {
    tool: Option<Tool>,
    input: Value,
}

/// The tools of Claude Code whose calls' arguments and accounts are their
/// tool kind's: <https://code.claude.com/docs/en/settings#tools-available-to-claude>.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Bash,
    Read,
    Write,
    Edit,
    MultiEdit,
    NotebookEdit,
    Grep,
    Glob,
    Agent,
    /// What older Claude Code names `Agent`.
    Task,
    Skill,
    WebFetch,
    WebSearch,
    #[expect(clippy::enum_variant_names, reason = "Claude Code's name of the tool")]
    ToolSearch,
}

impl Tool {
    const ALL: [Tool; 14] = [
        Tool::Bash,
        Tool::Read,
        Tool::Write,
        Tool::Edit,
        Tool::MultiEdit,
        Tool::NotebookEdit,
        Tool::Grep,
        Tool::Glob,
        Tool::Agent,
        Tool::Task,
        Tool::Skill,
        Tool::WebFetch,
        Tool::WebSearch,
        Tool::ToolSearch,
    ];

    fn named(name: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|tool| tool.name() == name)
    }

    fn name(self) -> &'static str {
        match self {
            Tool::Bash => "Bash",
            Tool::Read => "Read",
            Tool::Write => "Write",
            Tool::Edit => "Edit",
            Tool::MultiEdit => "MultiEdit",
            Tool::NotebookEdit => "NotebookEdit",
            Tool::Grep => "Grep",
            Tool::Glob => "Glob",
            Tool::Agent => "Agent",
            Tool::Task => "Task",
            Tool::Skill => "Skill",
            Tool::WebFetch => "WebFetch",
            Tool::WebSearch => "WebSearch",
            Tool::ToolSearch => "ToolSearch",
        }
    }

    /// Its kind's argument: the input field that holds it.
    fn argument(self) -> &'static str {
        match self {
            Tool::Bash => "command",
            Tool::Read | Tool::Write | Tool::Edit | Tool::MultiEdit => "file_path",
            Tool::NotebookEdit => "notebook_path",
            Tool::Grep | Tool::Glob => "pattern",
            Tool::Agent | Tool::Task => "description",
            Tool::Skill => "skill",
            Tool::WebFetch => "url",
            Tool::WebSearch | Tool::ToolSearch => "query",
        }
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
        let at = timestamp(&event["timestamp"]);
        let thread = match event["parent_tool_use_id"].as_str() {
            Some(call) => Thread::SubAgent {
                call: call.to_string(),
            },
            None => Thread::Main,
        };
        let blocks = event["message"]["content"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        match event["type"].as_str() {
            Some("assistant") => blocks
                .into_iter()
                .map(|block| self.assistant(block, at, &thread))
                .collect(),
            Some("user") => self.user(&event, blocks, at, &thread),
            _ if is_progress(&event) => {
                if event["subtype"] == "thinking_tokens" {
                    vec![Record::Thinking { at, thread }]
                } else {
                    vec![]
                }
            }
            _ => {
                let mut records = vec![];
                match event["subtype"].as_str() {
                    Some("init") => records.push(Record::Began {
                        at,
                        dir: event["cwd"].as_str().map(str::to_string),
                    }),
                    Some("task_notification") => {
                        if let Some(id) = event["tool_use_id"].as_str() {
                            records.push(Record::BackgroundEnded {
                                at,
                                id: id.to_string(),
                                how: text(&event["status"]),
                            });
                        }
                    }
                    _ => {}
                }
                records.push(Record::Event { at, value: event });
                records
            }
        }
    }

    fn assistant(&mut self, block: Value, at: Option<Timestamp>, thread: &Thread) -> Record {
        let thread = thread.clone();
        match block["type"].as_str() {
            Some("text") => Record::Message {
                at,
                thread,
                text: text(&block["text"]),
            },
            // A thinking block can hold only a signature:
            // <https://platform.claude.com/docs/en/build-with-claude/thinking#controlling-thinking-display>.
            Some("thinking") => Record::Thought {
                at,
                thread,
                held: Held::Text(text(&block["thinking"])),
            },
            Some("redacted_thinking") => Record::Thought {
                at,
                thread,
                held: Held::Redacted(block),
            },
            Some("tool_use") => {
                let id = text(&block["id"]);
                let name = text(&block["name"]);
                let input = block["input"].clone();
                let tool = Tool::named(&name);
                let argument = tool
                    .and_then(|tool| input[tool.argument()].as_str())
                    .or_else(|| {
                        input
                            .as_object()
                            .and_then(|input| input.values().find_map(Value::as_str))
                    })
                    .unwrap_or_default()
                    .to_string();
                self.calls.insert(
                    id.clone(),
                    Called {
                        tool,
                        input: input.clone(),
                    },
                );
                Record::Call {
                    at,
                    thread,
                    id,
                    tool: name,
                    argument,
                    input,
                }
            }
            _ => Record::Other {
                at,
                thread,
                value: block,
            },
        }
    }

    fn user(
        &self,
        event: &Value,
        blocks: Vec<Value>,
        at: Option<Timestamp>,
        thread: &Thread,
    ) -> Vec<Record> {
        let mut records = vec![];
        if let Some(prompt) = event["message"]["content"].as_str() {
            records.push(Record::Context {
                at,
                thread: thread.clone(),
                text: prompt.to_string(),
            });
        }
        let results = blocks
            .iter()
            .filter(|block| block["type"] == "tool_result")
            .count();
        for block in blocks {
            records.push(match block["type"].as_str() {
                Some("tool_result") => {
                    let id = text(&block["tool_use_id"]);
                    let (text, other) = result_content(&block["content"]);
                    let details = if results == 1 {
                        event["tool_use_result"].clone()
                    } else {
                        Value::Null
                    };
                    let error = block["is_error"].as_bool().unwrap_or(false);
                    let outcome = outcome(self.calls.get(&id), error, &text, &details);
                    Record::Returned {
                        at,
                        id,
                        text,
                        other,
                        details,
                        outcome,
                    }
                }
                Some("text") => Record::Context {
                    at,
                    thread: thread.clone(),
                    text: text(&block["text"]),
                },
                _ => Record::Other {
                    at,
                    thread: thread.clone(),
                    value: block,
                },
            });
        }
        if results > 1 && !event["tool_use_result"].is_null() {
            records.push(Record::Other {
                at,
                thread: thread.clone(),
                value: serde_json::json!({"tool_use_result": event["tool_use_result"]}),
            });
        }
        records
    }
}

/// How the call `called` went, as its result says: whether it is an
/// `error`, its `text` and its `details`, Claude Code's `tool_use_result`.
fn outcome(called: Option<&Called>, error: bool, text: &str, details: &Value) -> Outcome {
    let tool = called.and_then(|called| called.tool);
    if error {
        let text = text.trim();
        let exit = (tool == Some(Tool::Bash))
            .then(|| {
                text.lines()
                    .next()?
                    .strip_prefix("Exit code ")?
                    .parse()
                    .ok()
            })
            .flatten();
        let said = match exit {
            Some(_) => text,
            None => text
                .trim_start_matches("<tool_use_error>")
                .trim_end_matches("</tool_use_error>"),
        };
        return Outcome::Failed {
            exit,
            error: said.to_string(),
        };
    }
    let Some(tool) = tool else {
        return Outcome::Said;
    };
    match tool {
        Tool::Bash if details["interrupted"] == true => Outcome::Interrupted,
        Tool::Bash if details["backgroundTaskId"].is_string() => Outcome::MovedToBackground,
        Tool::Bash => Outcome::Exited {
            lines: text.lines().count(),
        },
        Tool::Read => Outcome::Read {
            lines: details["file"]["numLines"].as_u64().map_or_else(
                || text.lines().count(),
                |n| usize::try_from(n).unwrap_or(usize::MAX),
            ),
        },
        Tool::Write => Outcome::Wrote {
            lines: called
                .and_then(|called| called.input["content"].as_str())
                .unwrap_or_default()
                .lines()
                .count(),
        },
        Tool::Edit | Tool::MultiEdit | Tool::NotebookEdit => Outcome::Edited,
        Tool::Skill => Outcome::Loaded,
        Tool::Agent | Tool::Task => match details["status"].as_str() {
            Some("completed") => Outcome::SubAgentDone {
                tool_uses: details["totalToolUseCount"].as_u64().unwrap_or(0),
                seconds: details["totalDurationMs"].as_u64().map(|ms| ms / 1000),
            },
            Some("async_launched") => Outcome::SubAgentInBackground,
            _ => Outcome::Said,
        },
        Tool::Grep | Tool::Glob | Tool::WebFetch | Tool::WebSearch | Tool::ToolSearch => {
            Outcome::Said
        }
    }
}

/// Whether `event` only says how work goes on, such as a sub-agent's
/// progress or the main agent's thinking.
fn is_progress(event: &Value) -> bool {
    event["type"] == "tool_progress"
        || ["thinking_tokens", "task_progress"]
            .contains(&event["subtype"].as_str().unwrap_or_default())
}

fn timestamp(value: &Value) -> Option<Timestamp> {
    value.as_str().and_then(|text| text.parse().ok())
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

/// A tool result's text, its text blocks joined, and its other blocks.
fn result_content(content: &Value) -> (String, Vec<Value>) {
    match content {
        Value::String(text) => (text.clone(), vec![]),
        Value::Array(blocks) => {
            let (texts, other): (Vec<&Value>, Vec<&Value>) =
                blocks.iter().partition(|block| block["type"] == "text");
            let texts: Vec<&str> = texts
                .iter()
                .filter_map(|block| block["text"].as_str())
                .collect();
            (texts.join("\n"), other.into_iter().cloned().collect())
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => {
            (String::new(), vec![])
        }
    }
}
