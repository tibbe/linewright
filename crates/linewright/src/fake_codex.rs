//! A stand-in for OpenAI Codex's `codex app-server`: it carries out the
//! [`Scenario`] in `<path>.json`, where `<path>` is the path it was invoked
//! by, speaking JSON-RPC on its standard streams, one message to a line and
//! without a `jsonrpc` member, as Codex 0.180.0 was seen to
//! (<https://developers.openai.com/codex/app-server#protocol>). It keeps its
//! [`Threads`] in `<path>.threads.json`, so that a later invocation resumes
//! them, and appends each line it reads to `<path>.received.jsonl`.

pub mod scenario;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{BufRead as _, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context as _, bail};
use scenario::{
    KeptThread, KeptTurn, RECEIVED_SUFFIX, STAGE_VARIABLE, Scenario, Step, THREADS_SUFFIX, Threads,
    Usage, sub_agent_thread, sub_agent_turn, thread_id, turn_id,
};
use serde_json::{Value, json};

use crate::fake_claude::{Invoked, OWN_SESSION, beside, commit, log, say, suffixed};

/// How far ahead of the system's clock the times the fake tells are, as
/// its scenario says.
static AHEAD_MILLIS: std::sync::OnceLock<i64> = std::sync::OnceLock::new();

/// The time now, in milliseconds since the Unix epoch, as the fake tells it.
#[expect(
    clippy::disallowed_methods,
    reason = "a fake program, which keeps the real time of what it stands for"
)]
fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis() + AHEAD_MILLIS.get().copied().unwrap_or(0)
}

/// How long the fake hanging sleeps.
const HANGS_FOR: Duration = Duration::from_secs(300);

/// The code Codex 0.180.0 was seen to refuse a request with that names a
/// thread it does not keep, JSON-RPC's for an invalid request:
/// <https://www.jsonrpc.org/specification#error_object>.
const INVALID_REQUEST: i64 = -32600;

/// JSON-RPC's code for invalid parameters:
/// <https://www.jsonrpc.org/specification#error_object>.
const INVALID_PARAMS: i64 = -32602;

/// JSON-RPC's code for a method the server does not have:
/// <https://www.jsonrpc.org/specification#error_object>.
const METHOD_NOT_FOUND: i64 = -32601;

pub fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os();
    let invoked = args.next().context("no argv[0]")?;
    let args: Vec<OsString> = args.collect();
    match args.first().and_then(|arg| arg.to_str()) {
        Some(OWN_SESSION) => {
            let pid = args.get(1).context("no PID file")?;
            return crate::fake_claude::in_own_session(std::path::Path::new(pid));
        }
        Some("--version") => {
            say("codex-cli 0.180.0 (fake)")?;
            return Ok(());
        }
        Some("app-server") => {}
        _ => bail!("the fake codex runs only as `codex app-server`, given {args:?}"),
    }
    let scenario: Scenario = beside(&invoked)?;
    let _ = AHEAD_MILLIS.set(scenario.stamped_ahead_millis.unwrap_or(0));
    let mut server = Server {
        scenario,
        args,
        threads: suffixed(&invoked, THREADS_SUFFIX)?,
        received: suffixed(&invoked, RECEIVED_SUFFIX)?,
        lines: Box::new(std::io::stdin().lock().lines()),
        opened: None,
        next_request: 0,
        usage: BTreeMap::new(),
        sub_agents: 0,
    };
    server.serve()
}

/// A thread the server has opened.
struct Opened {
    id: String,
    how: HowOpened,
}

/// How the server opened a thread, which picks the steps of a turn in it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HowOpened {
    Started,
    Resumed,
    Forked,
}

/// The turn the server is in.
struct InTurn {
    thread: String,
    id: String,
    prompt: String,
}

struct Server {
    scenario: Scenario,
    args: Vec<OsString>,
    threads: PathBuf,
    received: PathBuf,
    lines: Box<dyn Iterator<Item = std::io::Result<String>>>,
    opened: Option<Opened>,
    next_request: u64,
    /// What the requests of each thread it does not keep, such as a
    /// sub-agent's, have used.
    usage: BTreeMap<String, Usage>,
    /// How many sub-agents it has spawned.
    sub_agents: usize,
}

type Answer = Result<Value, (i64, String)>;

impl Server {
    /// Answers each request until standard input ends.
    fn serve(&mut self) -> anyhow::Result<()> {
        while let Some(message) = self.read()? {
            let (Some(method), Some(id)) = (message["method"].as_str(), message.get("id")) else {
                continue;
            };
            let id = id.clone();
            let params = &message["params"];
            let answer = match method {
                "initialize" => Ok(json!({
                    "userAgent": "linewright/0.180.0 (fake)",
                    "codexHome": std::env::var("HOME").unwrap_or_default() + "/.codex",
                    "platformFamily": "unix",
                    "platformOs": "linux",
                })),
                "account/login/start" => login(params),
                "thread/start" => self.start(params),
                "thread/resume" => self.resume(params),
                "thread/fork" => self.fork(params),
                "account/rateLimits/read" => self.rate_limits(),
                "turn/start" => {
                    let turn = self.begin_turn(params);
                    match turn {
                        Ok((answer, turn)) => {
                            answered(&id, Ok(answer))?;
                            if let Some(status) = self.carry_out_turn(&turn)? {
                                std::process::exit(status);
                            }
                            continue;
                        }
                        Err(refused) => Err(refused),
                    }
                }
                other => Err((METHOD_NOT_FOUND, format!("Method not found: {other}"))),
            };
            let logged_in = method == "account/login/start" && answer.is_ok();
            answered(&id, answer)?;
            if logged_in {
                notify(
                    "account/login/completed",
                    &json!({"loginId": null, "success": true, "error": null}),
                )?;
            }
        }
        Ok(())
    }

    /// The next message on standard input, appended to the file of those
    /// received; `None` once it ends.
    fn read(&mut self) -> anyhow::Result<Option<Value>> {
        let Some(line) = self.lines.next() else {
            return Ok(None);
        };
        let line = line?;
        let mut received = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.received)?;
        writeln!(received, "{line}")?;
        Ok(Some(serde_json::from_str(&line).with_context(|| {
            format!("the fake codex read a line that is not JSON: {line}")
        })?))
    }

    fn kept(&self) -> anyhow::Result<Threads> {
        Threads::read(&self.threads)
    }

    /// The model a thread opened with `params` runs on: the scenario's,
    /// else the one `params` asks for, else `otherwise`.
    fn model(&self, params: &Value, otherwise: &str) -> String {
        self.scenario
            .model
            .clone()
            .or_else(|| params["model"].as_str().map(str::to_string))
            .unwrap_or_else(|| otherwise.into())
    }

    /// Keeps a new thread in `threads` on `model`, holding `turns` that
    /// used `usage`, opened as `how` says, and gives its ID.
    fn open_new(
        &mut self,
        mut threads: Threads,
        model: &str,
        turns: Vec<KeptTurn>,
        usage: Usage,
        how: HowOpened,
    ) -> Result<String, (i64, String)> {
        let id = thread_id(threads.0.len() + 1);
        threads.0.insert(
            id.clone(),
            KeptThread {
                model: model.to_string(),
                turns,
                usage,
            },
        );
        threads.write(&self.threads).map_err(|e| internal(&e))?;
        self.opened = Some(Opened {
            id: id.clone(),
            how,
        });
        Ok(id)
    }

    fn start(&mut self, params: &Value) -> Answer {
        let threads = self.kept().map_err(|e| internal(&e))?;
        let model = self.model(params, "gpt-5.5");
        let id = self.open_new(
            threads,
            &model,
            vec![],
            Usage::default(),
            HowOpened::Started,
        )?;
        Ok(thread_opened(&id, &model, params, None, &[]))
    }

    fn resume(&mut self, params: &Value) -> Answer {
        let threads = self.kept().map_err(|e| internal(&e))?;
        let id = params["threadId"].as_str().unwrap_or_default();
        let Some(thread) = threads.0.get(id) else {
            return Err((
                INVALID_REQUEST,
                format!("no rollout found for thread id {id}"),
            ));
        };
        let model = self.scenario.model.clone().unwrap_or(thread.model.clone());
        if let Some(last) = thread.turns.last() {
            // Codex tells a resumed thread's usage restored, under its last
            // turn: <https://github.com/openai/codex/blob/main/codex-rs/app-server/src/request_processors/token_usage_replay.rs>.
            // The fake keeps no last request apart, and tells all as it.
            token_usage(id, &last.id, thread.usage, thread.usage).map_err(|e| internal(&e))?;
        }
        self.opened = Some(Opened {
            id: id.to_string(),
            how: HowOpened::Resumed,
        });
        Ok(thread_opened(id, &model, params, None, &thread.turns))
    }

    /// Forks the thread `params` names into a new one, which keeps its
    /// turns through `lastTurnId`, inclusive, where it is given, else all of
    /// them, as Codex 0.180.0 documents
    /// (<https://developers.openai.com/codex/app-server#threads>).
    fn fork(&mut self, params: &Value) -> Answer {
        let threads = self.kept().map_err(|e| internal(&e))?;
        let from = params["threadId"].as_str().unwrap_or_default();
        let Some(forked) = threads.0.get(from) else {
            return Err((
                INVALID_REQUEST,
                format!("no rollout found for thread id {from}"),
            ));
        };
        let mut turns = forked.turns.clone();
        if let Some(last) = params["lastTurnId"].as_str()
            && !self.scenario.fork_ignores_last_turn_id
        {
            let Some(at) = turns.iter().position(|turn| turn.id == last) else {
                return Err((
                    INVALID_REQUEST,
                    format!("turn {last} not found in thread {from}"),
                ));
            };
            turns.truncate(at + 1);
        }
        let model = self.model(params, &forked.model);
        let usage = forked.usage;
        let id = self.open_new(threads, &model, turns.clone(), usage, HowOpened::Forked)?;
        Ok(thread_opened(&id, &model, params, Some(from), &turns))
    }

    /// The answer to `account/rateLimits/read`, as Codex 0.180.0 was seen
    /// to refuse it where it is signed in with an API key.
    fn rate_limits(&self) -> Answer {
        match &self.scenario.rate_limits {
            Some(snapshot) => Ok(json!({
                "rateLimits": snapshot,
                "rateLimitsByLimitId": self.scenario.rate_limits_by_limit_id,
            })),
            None => Err((
                INVALID_REQUEST,
                "chatgpt authentication required to read rate limits".into(),
            )),
        }
    }

    /// Starts the turn `params` asks for, keeping it in its thread, and
    /// gives the answer to `turn/start`.
    fn begin_turn(&mut self, params: &Value) -> Result<(Value, InTurn), (i64, String)> {
        let thread = params["threadId"].as_str().unwrap_or_default();
        if self
            .opened
            .as_ref()
            .is_none_or(|opened| opened.id != thread)
        {
            return Err((INVALID_REQUEST, format!("thread not found: {thread}")));
        }
        let prompt = params["input"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|input| input["type"] == "text")
            .filter_map(|input| input["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let mut threads = self.kept().map_err(|e| internal(&e))?;
        let id = turn_id(threads.turns() + 1);
        threads
            .0
            .get_mut(thread)
            .ok_or_else(|| (INVALID_REQUEST, format!("thread not found: {thread}")))?
            .turns
            .push(KeptTurn {
                id: id.clone(),
                prompt: prompt.clone(),
                messages: vec![],
            });
        threads.write(&self.threads).map_err(|e| internal(&e))?;
        let answer = json!({"turn": turn_json(&id, "inProgress", &Value::Null)});
        Ok((
            answer,
            InTurn {
                thread: thread.to_string(),
                id,
                prompt,
            },
        ))
    }

    /// Carries out the scenario's steps for `turn`, returning the status to
    /// exit with if a step ends the fake.
    fn carry_out_turn(&mut self, turn: &InTurn) -> anyhow::Result<Option<i32>> {
        notify(
            "turn/started",
            &json!({"threadId": turn.thread, "turn": turn_json(&turn.id, "inProgress", &Value::Null)}),
        )?;
        item(
            turn,
            &turn.thread,
            &json!({
                "type": "userMessage",
                "id": format!("{}-prompt", turn.id),
                "content": [{"type": "text", "text": turn.prompt, "text_elements": []}],
            }),
        )?;
        let how = self.opened.as_ref().map(|opened| opened.how);
        let steps = std::env::var(STAGE_VARIABLE)
            .ok()
            .and_then(|stage| self.scenario.stages.get(&stage).cloned());
        let reopened = match how {
            Some(HowOpened::Resumed) => &self.scenario.resumed,
            Some(HowOpened::Forked) => &self.scenario.forked,
            Some(HowOpened::Started) | None => &None,
        };
        let steps = reopened
            .clone()
            .or(steps)
            .unwrap_or_else(|| self.scenario.turn.clone());
        for (index, step) in steps.into_iter().enumerate() {
            if let Some(status) = self.carry_out(step, index, turn)? {
                return Ok(Some(status));
            }
        }
        Ok(None)
    }

    /// Carries out `step`, the `index`th of `turn`'s, returning the status
    /// to exit with if the step ends the fake.
    #[expect(
        clippy::disallowed_methods,
        reason = "a fake program, which keeps the real time of what it stands for"
    )]
    fn carry_out(
        &mut self,
        step: Step,
        index: usize,
        turn: &InTurn,
    ) -> anyhow::Result<Option<i32>> {
        match step {
            Step::Log { dir } => log(
                &dir,
                &Invoked {
                    args: &self.args,
                    prompt: &turn.prompt,
                },
            )?,
            Step::AgentMessage { text, thread } => {
                let thread = thread.unwrap_or_else(|| turn.thread.clone());
                if thread == turn.thread {
                    let mut threads = self.kept()?;
                    if let Some(kept) = threads
                        .0
                        .get_mut(&thread)
                        .and_then(|kept| kept.turns.last_mut())
                    {
                        kept.messages.push(text.clone());
                    }
                    threads.write(&self.threads)?;
                }
                item(
                    turn,
                    &thread,
                    &json!({
                        "type": "agentMessage",
                        "id": format!("{}-{index}", turn.id),
                        "text": text,
                        "phase": null,
                    }),
                )?;
            }
            Step::TokenUsage { usage, thread } => {
                let thread = thread.unwrap_or_else(|| turn.thread.clone());
                let mut threads = self.kept()?;
                let total = if let Some(kept) = threads.0.get_mut(&thread) {
                    kept.usage = kept.usage.plus(usage);
                    let total = kept.usage;
                    threads.write(&self.threads)?;
                    total
                } else {
                    let total = self.usage.entry(thread.clone()).or_default();
                    *total = total.plus(usage);
                    *total
                };
                token_usage(&thread, &turn.id, usage, total)?;
            }
            Step::Started { item, thread } => {
                item_started(turn, thread.as_deref().unwrap_or(&turn.thread), &item)?;
            }
            Step::Completed { item, thread } => {
                item_completed(turn, thread.as_deref().unwrap_or(&turn.thread), &item)?;
            }
            Step::SubAgent {
                role,
                prompt,
                steps,
            } => return self.sub_agent(turn, index, role.as_deref(), &prompt, steps),
            Step::Stream(messages) => {
                for message in messages {
                    say(&message.to_string())?;
                }
            }
            Step::Request { method, params } => self.request(&method, &params)?,
            Step::Complete => completed(turn, "completed", &Value::Null)?,
            Step::Fail { info, message } => {
                completed(turn, "failed", &turn_error(&info, &message))?;
            }
            Step::Interrupt => completed(turn, "interrupted", &Value::Null)?,
            Step::RateLimits(snapshot) => {
                notify(
                    "account/rateLimits/updated",
                    &json!({"rateLimits": snapshot}),
                )?;
            }
            Step::Error {
                info,
                message,
                will_retry,
            } => notify(
                "error",
                &json!({
                    "error": turn_error(&info, &message),
                    "threadId": turn.thread,
                    "turnId": turn.id,
                    "willRetry": will_retry,
                }),
            )?,
            Step::Stderr(text) => {
                let mut stderr = std::io::stderr();
                stderr.write_all(text.as_bytes())?;
                stderr.flush()?;
            }
            Step::Commit {
                path,
                contents,
                message,
            } => commit(&path, &contents, &message)?,
            Step::Ring(bell) => std::fs::OpenOptions::new()
                .write(true)
                .open(&bell)
                .and_then(|mut bell| bell.write_all(b"\n"))
                .with_context(|| format!("ringing the bell {}", bell.display()))?,
            Step::WaitFor(gate) => linewright_core::testing::wait_at_turnstile(&gate)
                .with_context(|| format!("waiting at the turnstile {}", gate.display()))?,
            Step::Sleep(millis) => std::thread::sleep(Duration::from_millis(millis)),
            Step::LeaveInOwnSession { pid } => crate::fake_claude::leave_in_own_session(&pid)?,
            Step::Hang => std::thread::sleep(HANGS_FOR),
            Step::Exit(status) => return Ok(Some(status)),
        }
        Ok(None)
    }

    /// Spawns a sub-agent of `role` from `turn`'s thread, sent `prompt`, as
    /// the `index`th step of `turn`, and carries out `steps` in its turn,
    /// returning the status to exit with if a step ends the fake.
    fn sub_agent(
        &mut self,
        turn: &InTurn,
        index: usize,
        role: Option<&str>,
        prompt: &str,
        steps: Vec<Step>,
    ) -> anyhow::Result<Option<i32>> {
        let spawn = |status: &str, receivers: &[&str]| {
            json!({
                "type": "collabAgentToolCall",
                "id": format!("{}-{index}", turn.id),
                "tool": "spawnAgent",
                "status": status,
                "senderThreadId": turn.thread,
                "receiverThreadIds": receivers,
                "prompt": prompt,
                "model": null,
                "reasoningEffort": null,
                "agentsStates": {},
            })
        };
        self.sub_agents += 1;
        let thread = sub_agent_thread(self.sub_agents);
        let in_sub_agent = InTurn {
            thread: thread.clone(),
            id: sub_agent_turn(self.sub_agents),
            prompt: prompt.to_string(),
        };
        item_started(turn, &turn.thread, &spawn("inProgress", &[]))?;
        notify(
            "thread/started",
            &json!({"thread": {
                "id": thread,
                "parentThreadId": turn.thread,
                "agentRole": role,
                "agentNickname": null,
                "status": {"type": "active", "activeFlags": []},
            }}),
        )?;
        item_completed(turn, &turn.thread, &spawn("completed", &[&thread]))?;
        notify(
            "turn/started",
            &json!({"threadId": thread, "turn": turn_json(&in_sub_agent.id, "inProgress", &Value::Null)}),
        )?;
        for (n, step) in steps.into_iter().enumerate() {
            if let Some(status) = self.carry_out(step, n, &in_sub_agent)? {
                return Ok(Some(status));
            }
        }
        completed(&in_sub_agent, "completed", &Value::Null)?;
        Ok(None)
    }

    /// Sends a request of `method` with `params` and reads on until it is
    /// answered.
    fn request(&mut self, method: &str, params: &Value) -> anyhow::Result<()> {
        let id = self.next_request;
        self.next_request += 1;
        say(&json!({"id": id, "method": method, "params": params}).to_string())?;
        while let Some(message) = self.read()? {
            if message["id"] == id && message.get("method").is_none() {
                return Ok(());
            }
        }
        bail!("standard input ended before the request {id} of {method} was answered")
    }
}

fn internal(error: &anyhow::Error) -> (i64, String) {
    (-32603, format!("{error:#}"))
}

/// The answer to `account/login/start`, which the fake takes only with an
/// API key.
fn login(params: &Value) -> Answer {
    match (params["type"].as_str(), params["apiKey"].as_str()) {
        (Some("apiKey"), Some(_)) => Ok(json!({"type": "apiKey"})),
        _ => Err((
            INVALID_PARAMS,
            format!("the fake signs in only with an API key: {params}"),
        )),
    }
}

/// The answer to `thread/start`, `thread/resume` or `thread/fork` of the
/// thread `id` on `model`, sent `params`, forked from the thread
/// `forked_from`, if any, and holding `turns`, as Codex 0.180.0 was seen
/// to give it.
fn thread_opened(
    id: &str,
    model: &str,
    params: &Value,
    forked_from: Option<&str>,
    turns: &[KeptTurn],
) -> Value {
    let cwd = params["cwd"].clone();
    let turns: Vec<Value> = turns
        .iter()
        .map(|turn| turn_json(&turn.id, "completed", &Value::Null))
        .collect();
    json!({
        "thread": {
            "id": id,
            "sessionId": id,
            "forkedFromId": forked_from,
            "parentThreadId": null,
            "preview": "",
            "ephemeral": false,
            "modelProvider": "openai",
            "model": model,
            "cwd": cwd,
            "cliVersion": "0.180.0",
            "status": {"type": "idle"},
            "turns": turns,
        },
        "model": model,
        "modelProvider": "openai",
        "cwd": cwd,
        "approvalPolicy": params["approvalPolicy"],
        "approvalsReviewer": "user",
        "sandbox": {"type": "dangerFullAccess"},
        "reasoningEffort": null,
    })
}

/// A turn's error saying `message`, whose error info is `info`.
fn turn_error(info: &Value, message: &str) -> Value {
    json!({"message": message, "codexErrorInfo": info, "additionalDetails": null})
}

/// A turn of the ID `id` with `status`, and `error`, if it is not null.
fn turn_json(id: &str, status: &str, error: &Value) -> Value {
    json!({
        "id": id,
        "items": [],
        "itemsView": "notLoaded",
        "status": status,
        "error": error,
    })
}

fn answered(id: &Value, answer: Answer) -> anyhow::Result<()> {
    let message = match answer {
        Ok(result) => json!({"id": id, "result": result}),
        Err((code, message)) => json!({"id": id, "error": {"code": code, "message": message}}),
    };
    say(&message.to_string())?;
    Ok(())
}

fn notify(method: &str, params: &Value) -> anyhow::Result<()> {
    let at = now_millis();
    say(&json!({"method": method, "params": params, "emittedAtMs": at}).to_string())?;
    Ok(())
}

/// Tells `item` of `turn` started and completed in `thread`.
fn item(turn: &InTurn, thread: &str, item: &Value) -> anyhow::Result<()> {
    item_started(turn, thread, item)?;
    item_completed(turn, thread, item)
}

/// Tells `item` of `turn` started in `thread`.
fn item_started(turn: &InTurn, thread: &str, item: &Value) -> anyhow::Result<()> {
    notify(
        "item/started",
        &json!({"item": item, "threadId": thread, "turnId": turn.id, "startedAtMs": now_millis()}),
    )
}

/// Tells `item` of `turn` completed in `thread`.
fn item_completed(turn: &InTurn, thread: &str, item: &Value) -> anyhow::Result<()> {
    notify(
        "item/completed",
        &json!({"item": item, "threadId": thread, "turnId": turn.id, "completedAtMs": now_millis()}),
    )
}

/// Tells a request of the turn `turn` in `thread` used `last`, the thread's
/// requests having used `total`.
fn token_usage(thread: &str, turn: &str, last: Usage, total: Usage) -> anyhow::Result<()> {
    let breakdown = |usage: Usage| {
        json!({
            "inputTokens": usage.input,
            "cachedInputTokens": usage.cached_input,
            "cacheWriteInputTokens": usage.cache_write_input,
            "outputTokens": usage.output,
            "reasoningOutputTokens": usage.reasoning_output,
            "totalTokens": usage.input + usage.output,
        })
    };
    notify(
        "thread/tokenUsage/updated",
        &json!({
            "threadId": thread,
            "turnId": turn,
            "tokenUsage": {
                "last": breakdown(last),
                "total": breakdown(total),
                "modelContextWindow": 272_000,
            },
        }),
    )
}

/// Tells `turn` completed with `status`, and `error`, if it is not null.
fn completed(turn: &InTurn, status: &str, error: &Value) -> anyhow::Result<()> {
    notify(
        "turn/completed",
        &json!({"threadId": turn.thread, "turn": turn_json(&turn.id, status, error)}),
    )
}
