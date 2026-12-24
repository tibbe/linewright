//! The messages of `codex app-server`'s protocol that the harness sends and
//! reads: <https://developers.openai.com/codex/app-server>.
//!
//! Each type reads the messages of a newer Codex too. It passes over the
//! fields it does not know, and a value it does not know, such as a new
//! status, reads as its catch-all. [`drift`] checks them against a schema
//! that `codex app-server generate-json-schema` wrote.

use std::collections::BTreeMap;

use linewright_core::domain::Timestamp;
use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The methods the harness calls, notifies, handles and answers.
pub mod method {
    pub const INITIALIZE: &str = "initialize";
    pub const INITIALIZED: &str = "initialized";
    pub const LOGIN: &str = "account/login/start";
    pub const THREAD_START: &str = "thread/start";
    pub const THREAD_RESUME: &str = "thread/resume";
    pub const THREAD_FORK: &str = "thread/fork";
    pub const TURN_START: &str = "turn/start";
    pub const RATE_LIMITS_READ: &str = "account/rateLimits/read";

    pub const THREAD_STARTED: &str = "thread/started";
    pub const TOKEN_USAGE_UPDATED: &str = "thread/tokenUsage/updated";
    pub const TURN_STARTED: &str = "turn/started";
    pub const ITEM_STARTED: &str = "item/started";
    pub const ITEM_COMPLETED: &str = "item/completed";
    pub const TURN_COMPLETED: &str = "turn/completed";
    pub const RATE_LIMITS_UPDATED: &str = "account/rateLimits/updated";

    pub const COMMAND_APPROVAL: &str = "item/commandExecution/requestApproval";
    pub const FILE_CHANGE_APPROVAL: &str = "item/fileChange/requestApproval";
    pub const PERMISSIONS_APPROVAL: &str = "item/permissions/requestApproval";
    pub const USER_INPUT: &str = "item/tool/requestUserInput";
    pub const ELICITATION: &str = "mcpServer/elicitation/request";
    pub const EXEC_COMMAND_APPROVAL: &str = "execCommandApproval";
    pub const APPLY_PATCH_APPROVAL: &str = "applyPatchApproval";
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub client_info: ClientInfo,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
}

/// A sign-in with an OpenAI API key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyLogin {
    pub r#type: ApiKeyType,
    pub api_key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApiKeyType {
    #[serde(rename = "apiKey")]
    ApiKey,
}

/// That the server never asks for an approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalPolicy {
    #[serde(rename = "never")]
    Never,
}

/// That the agent's commands run outside any sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SandboxMode {
    #[serde(rename = "danger-full-access")]
    DangerFullAccess,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartParams {
    pub cwd: String,
    pub model: String,
    pub approval_policy: ApprovalPolicy,
    pub sandbox: SandboxMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadResumeParams {
    pub thread_id: String,
    pub cwd: String,
    pub model: String,
    pub approval_policy: ApprovalPolicy,
    pub sandbox: SandboxMode,
}

/// A fork of the thread `thread_id` into a new thread, which keeps its
/// turns through `last_turn_id`, inclusive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadForkParams {
    pub thread_id: String,
    pub last_turn_id: String,
    pub cwd: String,
    pub model: String,
    pub approval_policy: ApprovalPolicy,
    pub sandbox: SandboxMode,
}

/// The answer to `thread/start`, to `thread/resume` and to `thread/fork`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadOpened {
    pub thread: Thread,
    /// The model the thread runs on.
    pub model: String,
    /// The directory the thread works in.
    #[serde(default)]
    pub cwd: Option<String>,
}

/// A thread, and the model it runs on, where Codex tells it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    /// The thread's turns, in order, where the answer shows them: the
    /// answers to `thread/resume` and `thread/fork` do, and others hold
    /// none, as the schema's `v2/Thread` says:
    /// <https://developers.openai.com/codex/app-server#threads>.
    #[serde(default)]
    pub turns: Vec<TurnId>,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnStartParams {
    pub thread_id: String,
    pub input: Vec<TextInput>,
    /// The reasoning effort, by its name: the server's default where it is
    /// `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextInput {
    pub r#type: TextType,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextType {
    #[serde(rename = "text")]
    Text,
}

/// The notice that a thread has started, such as a sub-agent's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadStarted {
    pub thread: Thread,
}

/// The notice of what a thread's model requests have used, told after a
/// request of a turn of the thread, and again with the usage restored when
/// a thread is resumed:
/// <https://github.com/openai/codex/blob/main/codex-rs/app-server/src/request_processors/token_usage_replay.rs>.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsageUpdated {
    pub thread_id: String,
    pub turn_id: String,
    pub token_usage: ThreadTokenUsage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadTokenUsage {
    /// What the last request used.
    pub last: TokenUsage,
    /// What all the thread's requests have used, those of its earlier
    /// turns and of the thread it was forked from included.
    pub total: TokenUsage,
}

/// What model requests used. The input includes the cached input and the
/// cache-write input, and the output includes the reasoning output, as
/// Codex's own status line counts them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    /// Absent from a Codex that does not count cache writes.
    #[serde(default)]
    pub cache_write_input_tokens: u64,
    pub output_tokens: u64,
}

/// The answer to `turn/start`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnStarted {
    pub turn: TurnId,
}

/// The notice that a turn has started, of the thread it runs in: a
/// sub-agent's turn runs in a thread of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnStartedNotification {
    pub thread_id: String,
}

/// The notice that a thread has started, such as a sub-agent's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadStartedNotification {
    pub thread: StartedThread,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedThread {
    pub id: String,
    /// The thread whose agent spawned it, where it is a sub-agent's.
    #[serde(default)]
    pub parent_thread_id: Option<String>,
    /// The role of the sub-agent it is of, if it was given one.
    #[serde(default)]
    pub agent_role: Option<String>,
}

/// What every notification of the server's carries beside its params.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Emitted {
    /// When the server sent it, in milliseconds since the Unix epoch.
    #[serde(default)]
    pub emitted_at_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnId {
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnCompleted {
    pub thread_id: String,
    pub turn: Turn,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub id: String,
    pub status: TurnStatus,
    #[serde(default)]
    pub error: Option<TurnError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnStatus {
    Completed,
    Interrupted,
    Failed,
    InProgress,
    /// A status this protocol does not know.
    #[serde(other, rename = "unknown")]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnError {
    pub message: String,
    #[serde(default)]
    pub codex_error_info: Option<Value>,
}

impl TurnError {
    /// The name of its error info, such as `usageLimitExceeded` or
    /// `httpConnectionFailed`: the info itself where it is a string, and
    /// its one member's name where it is an object.
    pub fn info(&self) -> Option<&str> {
        match self.codex_error_info.as_ref()? {
            Value::String(name) => Some(name),
            Value::Object(members) if members.len() == 1 => {
                members.keys().next().map(String::as_str)
            }
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_) => None,
        }
    }

    /// Whether it names a failure of OpenAI's service, or of the connection
    /// to it, which may not recur: an error info of [`TRANSIENT_ERRORS`],
    /// unless the HTTP status it carries says the request itself was
    /// refused, a status of 4xx other than 408 (Request Timeout) and 429
    /// (Too Many Requests):
    /// <https://www.rfc-editor.org/rfc/rfc9110#name-client-error-4xx>.
    pub fn is_transient(&self) -> bool {
        let Some(info) = self.info() else {
            return false;
        };
        let status = self
            .codex_error_info
            .as_ref()
            .and_then(|carried| carried[info][HTTP_STATUS].as_u64());
        TRANSIENT_ERRORS.contains(&info)
            && !status
                .is_some_and(|status| (400..500).contains(&status) && ![408, 429].contains(&status))
    }
}

/// The error info of a turn that the usage limit ended.
pub const USAGE_LIMIT_EXCEEDED: &str = "usageLimitExceeded";

/// The field of an error info's object that carries the HTTP status of the
/// response it failed on.
const HTTP_STATUS: &str = "httpStatusCode";

/// The error infos that name a failure of OpenAI's service, or of the
/// connection to it, which may not recur.
pub const TRANSIENT_ERRORS: [&str; 6] = [
    "serverOverloaded",
    "internalServerError",
    "httpConnectionFailed",
    "responseStreamConnectionFailed",
    "responseStreamDisconnected",
    "responseTooManyFailedAttempts",
];

/// The notice that the account's rate limits have changed, which tells
/// only what has: a window it leaves out is as it was.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitsUpdated {
    pub rate_limits: RateLimitSnapshot,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitsReadParams {
    /// The thread whose provider's limits are read.
    pub thread_id: String,
}

/// The answer to `account/rateLimits/read`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitsRead {
    /// The limits of the account's default limit.
    pub rate_limits: RateLimitSnapshot,
    /// The limits of each of the account's limits, by its ID.
    #[serde(default)]
    pub rate_limits_by_limit_id: Option<BTreeMap<String, RateLimitSnapshot>>,
}

/// The account's usage of one of its limits, in each of its windows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitSnapshot {
    /// The limit it is of, such as `codex`.
    #[serde(default)]
    pub limit_id: Option<String>,
    #[serde(default)]
    pub primary: Option<RateLimitWindow>,
    #[serde(default)]
    pub secondary: Option<RateLimitWindow>,
}

impl RateLimitSnapshot {
    /// Updates it as `newer`, of the same limit, says: each window `newer`
    /// tells replaces its own.
    pub fn update(&mut self, newer: &RateLimitSnapshot) {
        if newer.primary.is_some() {
            self.primary = newer.primary;
        }
        if newer.secondary.is_some() {
            self.secondary = newer.secondary;
        }
    }

    /// When the limit lifts, as far as the snapshot tells: once every
    /// window that has reached its limit resets. `None` where no window
    /// that has reached it says when it resets.
    pub fn resets_at(&self) -> Option<Timestamp> {
        [&self.primary, &self.secondary]
            .into_iter()
            .flatten()
            .filter(|window| window.used_percent >= FULL)
            .filter_map(|window| window.resets_at)
            .max()
    }
}

/// The share of a window used at its limit, in percent.
const FULL: i64 = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitWindow {
    #[serde(default)]
    pub used_percent: i64,
    /// When the window resets, which Codex tells in seconds since the Unix
    /// epoch.
    #[serde(default, with = "chrono::serde::ts_seconds_option")]
    pub resets_at: Option<Timestamp>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemCompleted {
    pub thread_id: String,
    pub turn_id: String,
    pub item: Value,
    /// When the item completed, in milliseconds since the Unix epoch.
    #[serde(default)]
    pub completed_at_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemStarted {
    pub thread_id: String,
    pub turn_id: String,
    pub item: Value,
    /// When the item started, in milliseconds since the Unix epoch.
    #[serde(default)]
    pub started_at_ms: Option<i64>,
}

/// An item of a thread, by its `type`.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    AgentMessage(AgentMessage),
    UserMessage(UserMessage),
    CommandExecution(CommandExecution),
    FileChange(FileChange),
    McpToolCall(McpToolCall),
    DynamicToolCall(DynamicToolCall),
    CollabToolCall(CollabToolCall),
    WebSearch(WebSearch),
    ImageView(ImageView),
    Reasoning(Reasoning),
    ContextCompaction,
    /// An item of a type the harness does not read, or that does not read
    /// as its type's.
    Other,
}

/// The `type` of a sub-agent's tool call, as Codex's documentation names
/// it, beside the schema's `collabAgentToolCall`:
/// <https://developers.openai.com/codex/app-server#items>.
const DOCUMENTED_COLLAB_TOOL_CALL: &str = "collabToolCall";

impl Item {
    pub fn of(item: &Value) -> Item {
        let read = match item["type"].as_str() {
            Some("agentMessage") => AgentMessage::deserialize(item).map(Item::AgentMessage),
            Some("userMessage") => UserMessage::deserialize(item).map(Item::UserMessage),
            Some("commandExecution") => {
                CommandExecution::deserialize(item).map(Item::CommandExecution)
            }
            Some("fileChange") => FileChange::deserialize(item).map(Item::FileChange),
            Some("mcpToolCall") => McpToolCall::deserialize(item).map(Item::McpToolCall),
            Some("dynamicToolCall") => {
                DynamicToolCall::deserialize(item).map(Item::DynamicToolCall)
            }
            Some("collabAgentToolCall" | DOCUMENTED_COLLAB_TOOL_CALL) => {
                CollabToolCall::deserialize(item).map(Item::CollabToolCall)
            }
            Some("webSearch") => WebSearch::deserialize(item).map(Item::WebSearch),
            Some("imageView") => ImageView::deserialize(item).map(Item::ImageView),
            Some("reasoning") => Reasoning::deserialize(item).map(Item::Reasoning),
            Some("contextCompaction") => return Item::ContextCompaction,
            _ => return Item::Other,
        };
        read.unwrap_or(Item::Other)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandExecution {
    pub id: String,
    pub command: String,
    pub status: ExecutionStatus,
    /// Its standard output and standard error, together, once it has any.
    #[serde(default)]
    pub aggregated_output: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
}

/// How far a command or a file change has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExecutionStatus {
    InProgress,
    Completed,
    Failed,
    Declined,
    #[serde(other, rename = "unknown")]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub id: String,
    pub changes: Vec<FileUpdateChange>,
    pub status: ExecutionStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileUpdateChange {
    pub path: String,
    pub kind: PatchChangeKind,
    /// A unified diff of an update, and the contents of an added file.
    pub diff: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchChangeKind {
    pub r#type: PatchChangeType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PatchChangeType {
    Add,
    Delete,
    Update,
    #[serde(other, rename = "unknown")]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpToolCall {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
    pub status: ToolStatus,
    #[serde(default)]
    pub result: Option<McpToolCallResult>,
    #[serde(default)]
    pub error: Option<McpToolCallError>,
}

/// How far a tool call has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolStatus {
    InProgress,
    Completed,
    Failed,
    #[serde(other, rename = "unknown")]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpToolCallResult {
    pub content: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolCallError {
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicToolCall {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
    pub status: ToolStatus,
    #[serde(default)]
    pub content_items: Option<Vec<Value>>,
    #[serde(default)]
    pub success: Option<bool>,
}

/// A call of a tool that spawns a sub-agent, or works with one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabToolCall {
    pub id: String,
    pub tool: CollabTool,
    pub status: CollabStatus,
    pub sender_thread_id: String,
    /// The threads of the sub-agents it works with: of a spawn, the
    /// sub-agent's own, once it has spawned.
    #[serde(default)]
    pub receiver_thread_ids: Vec<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    /// The last known state of each sub-agent it works with, by its
    /// thread.
    #[serde(default)]
    pub agents_states: std::collections::BTreeMap<String, CollabAgentState>,
}

impl CollabToolCall {
    /// What the last states of the sub-agents it works with say.
    pub fn said(&self) -> String {
        self.agents_states
            .values()
            .filter_map(|state| state.message.clone())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CollabTool {
    SpawnAgent,
    SendInput,
    ResumeAgent,
    Wait,
    CloseAgent,
    SendMessage,
    FollowupTask,
    InterruptAgent,
    ListAgents,
    #[serde(other, rename = "unknown")]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CollabStatus {
    InProgress,
    Completed,
    Failed,
    Interrupted,
    #[serde(other, rename = "unknown")]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollabAgentState {
    pub status: CollabAgentStatus,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CollabAgentStatus {
    PendingInit,
    Running,
    Interrupted,
    Completed,
    Errored,
    Shutdown,
    NotFound,
    #[serde(other, rename = "unknown")]
    Unknown,
}

impl CollabAgentStatus {
    /// Whether the sub-agent has stopped working.
    pub fn ended(self) -> bool {
        match self {
            CollabAgentStatus::Interrupted
            | CollabAgentStatus::Completed
            | CollabAgentStatus::Errored
            | CollabAgentStatus::Shutdown
            | CollabAgentStatus::NotFound => true,
            CollabAgentStatus::PendingInit
            | CollabAgentStatus::Running
            | CollabAgentStatus::Unknown => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebSearch {
    pub id: String,
    /// What it searches for, empty until the agent has said, and where it
    /// opens or searches a page.
    pub query: String,
    /// What it does, as a [`PageAction`] where it opens or searches a
    /// page.
    #[serde(default)]
    pub action: Option<Value>,
}

/// What a web search does with a page: opens it at `url`, or searches it
/// for `pattern`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageAction {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub pattern: Option<String>,
}

impl WebSearch {
    /// What it does with a page, if it opens or searches one.
    pub fn page(&self) -> Option<PageAction> {
        let action = self.action.as_ref()?;
        match action["type"].as_str() {
            Some("openPage" | "findInPage") => PageAction::deserialize(action).ok(),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageView {
    pub id: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reasoning {
    pub id: String,
    /// The sections of its summary.
    #[serde(default)]
    pub summary: Vec<String>,
    /// Its text, where the model gives it.
    #[serde(default)]
    pub content: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentMessage {
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserMessage {
    pub content: Vec<Value>,
}

impl UserMessage {
    /// The text of its text inputs, one after another.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter(|input| input["type"] == "text")
            .filter_map(|input| input["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The name the protocol gives `value`, a value of one of its enumerations.
pub fn name_of<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(name)) => name,
        _ => CATCH_ALL.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandApproval {
    pub decision: CommandDecision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandDecision {
    #[serde(rename = "acceptForSession")]
    AcceptForSession,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChangeApproval {
    pub decision: FileChangeDecision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileChangeDecision {
    #[serde(rename = "acceptForSession")]
    AcceptForSession,
}

/// The permissions a request for them asks for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermissionsRequest {
    #[serde(default)]
    pub permissions: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermissionsGrant {
    pub permissions: Value,
    pub scope: GrantScope,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GrantScope {
    #[serde(rename = "session")]
    Session,
}

/// The answer to the approvals of Codex's first protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub decision: ReviewDecision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewDecision {
    #[serde(rename = "approved_for_session")]
    ApprovedForSession,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Elicitation {
    pub action: ElicitationAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ElicitationAction {
    #[serde(rename = "decline")]
    Decline,
}

/// Where a schema defines a message: a definition, by its path under
/// `definitions`, or the alternative of one whose `type` is `tag`.
#[derive(Clone, Copy, Debug)]
enum Defined {
    At(&'static str),
    Variant { at: &'static str, tag: &'static str },
}

impl std::fmt::Display for Defined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Defined::At(at) => f.write_str(at),
            Defined::Variant { at, tag } => write!(f, "{at} ({tag})"),
        }
    }
}

/// The schema's lists of the methods of each kind of message.
const CLIENT_REQUESTS: &str = "ClientRequest";
const CLIENT_NOTIFICATIONS: &str = "ClientNotification";
const SERVER_NOTIFICATIONS: &str = "ServerNotification";
const SERVER_REQUESTS: &str = "ServerRequest";

/// Each method, the list of its kind, and the definition of its params.
const METHODS: [(&str, &str, Option<&str>); 22] = [
    (
        method::INITIALIZE,
        CLIENT_REQUESTS,
        Some("InitializeParams"),
    ),
    (method::INITIALIZED, CLIENT_NOTIFICATIONS, None),
    (
        method::LOGIN,
        CLIENT_REQUESTS,
        Some("v2/LoginAccountParams"),
    ),
    (
        method::THREAD_START,
        CLIENT_REQUESTS,
        Some("v2/ThreadStartParams"),
    ),
    (
        method::THREAD_RESUME,
        CLIENT_REQUESTS,
        Some("v2/ThreadResumeParams"),
    ),
    (
        method::THREAD_FORK,
        CLIENT_REQUESTS,
        Some("v2/ThreadForkParams"),
    ),
    (
        method::TURN_START,
        CLIENT_REQUESTS,
        Some("v2/TurnStartParams"),
    ),
    (
        method::THREAD_STARTED,
        SERVER_NOTIFICATIONS,
        Some("v2/ThreadStartedNotification"),
    ),
    (
        method::TOKEN_USAGE_UPDATED,
        SERVER_NOTIFICATIONS,
        Some("v2/ThreadTokenUsageUpdatedNotification"),
    ),
    (
        method::RATE_LIMITS_READ,
        CLIENT_REQUESTS,
        Some("v2/GetAccountRateLimitsParams"),
    ),
    (
        method::RATE_LIMITS_UPDATED,
        SERVER_NOTIFICATIONS,
        Some("v2/AccountRateLimitsUpdatedNotification"),
    ),
    (
        method::TURN_STARTED,
        SERVER_NOTIFICATIONS,
        Some("v2/TurnStartedNotification"),
    ),
    (
        method::ITEM_STARTED,
        SERVER_NOTIFICATIONS,
        Some("v2/ItemStartedNotification"),
    ),
    (
        method::ITEM_COMPLETED,
        SERVER_NOTIFICATIONS,
        Some("v2/ItemCompletedNotification"),
    ),
    (
        method::TURN_COMPLETED,
        SERVER_NOTIFICATIONS,
        Some("v2/TurnCompletedNotification"),
    ),
    (
        method::COMMAND_APPROVAL,
        SERVER_REQUESTS,
        Some("CommandExecutionRequestApprovalParams"),
    ),
    (
        method::FILE_CHANGE_APPROVAL,
        SERVER_REQUESTS,
        Some("FileChangeRequestApprovalParams"),
    ),
    (
        method::PERMISSIONS_APPROVAL,
        SERVER_REQUESTS,
        Some("PermissionsRequestApprovalParams"),
    ),
    (
        method::USER_INPUT,
        SERVER_REQUESTS,
        Some("ToolRequestUserInputParams"),
    ),
    (
        method::ELICITATION,
        SERVER_REQUESTS,
        Some("McpServerElicitationRequestParams"),
    ),
    (
        method::EXEC_COMMAND_APPROVAL,
        SERVER_REQUESTS,
        Some("ExecCommandApprovalParams"),
    ),
    (
        method::APPLY_PATCH_APPROVAL,
        SERVER_REQUESTS,
        Some("ApplyPatchApprovalParams"),
    ),
];

/// Each type's fields, as serde reads them, and where the schema defines
/// the type.
fn structs() -> Vec<(Shape, Defined)> {
    vec![
        (shape::<InitializeParams>(), Defined::At("InitializeParams")),
        (shape::<ClientInfo>(), Defined::At("ClientInfo")),
        (
            shape::<ApiKeyLogin>(),
            Defined::Variant {
                at: "v2/LoginAccountParams",
                tag: "apiKey",
            },
        ),
        (
            shape::<ThreadStartParams>(),
            Defined::At("v2/ThreadStartParams"),
        ),
        (
            shape::<ThreadResumeParams>(),
            Defined::At("v2/ThreadResumeParams"),
        ),
        (
            shape::<ThreadOpened>(),
            Defined::At("v2/ThreadStartResponse"),
        ),
        (
            shape::<ThreadOpened>(),
            Defined::At("v2/ThreadResumeResponse"),
        ),
        (
            shape::<ThreadForkParams>(),
            Defined::At("v2/ThreadForkParams"),
        ),
        (
            shape::<ThreadOpened>(),
            Defined::At("v2/ThreadForkResponse"),
        ),
        (shape::<Thread>(), Defined::At("v2/Thread")),
        (
            shape::<TurnStartParams>(),
            Defined::At("v2/TurnStartParams"),
        ),
        (
            shape::<TextInput>(),
            Defined::Variant {
                at: "v2/UserInput",
                tag: "text",
            },
        ),
        (
            shape::<ThreadStarted>(),
            Defined::At("v2/ThreadStartedNotification"),
        ),
        (
            shape::<TokenUsageUpdated>(),
            Defined::At("v2/ThreadTokenUsageUpdatedNotification"),
        ),
        (
            shape::<ThreadTokenUsage>(),
            Defined::At("v2/ThreadTokenUsage"),
        ),
        (shape::<TokenUsage>(), Defined::At("v2/TokenUsageBreakdown")),
        (shape::<TurnStarted>(), Defined::At("v2/TurnStartResponse")),
        (
            shape::<TurnStartedNotification>(),
            Defined::At("v2/TurnStartedNotification"),
        ),
        (shape::<TurnId>(), Defined::At("v2/Turn")),
        (
            shape::<TurnCompleted>(),
            Defined::At("v2/TurnCompletedNotification"),
        ),
        (shape::<Turn>(), Defined::At("v2/Turn")),
        (shape::<TurnError>(), Defined::At("v2/TurnError")),
        (
            shape::<ItemCompleted>(),
            Defined::At("v2/ItemCompletedNotification"),
        ),
        (
            shape::<RateLimitsUpdated>(),
            Defined::At("v2/AccountRateLimitsUpdatedNotification"),
        ),
        (
            shape::<RateLimitsReadParams>(),
            Defined::At("v2/GetAccountRateLimitsParams"),
        ),
        (
            shape::<RateLimitsRead>(),
            Defined::At("v2/GetAccountRateLimitsResponse"),
        ),
        (
            shape::<RateLimitSnapshot>(),
            Defined::At("v2/RateLimitSnapshot"),
        ),
        (
            shape::<RateLimitWindow>(),
            Defined::At("v2/RateLimitWindow"),
        ),
        (
            shape::<AgentMessage>(),
            Defined::Variant {
                at: "v2/ThreadItem",
                tag: "agentMessage",
            },
        ),
        (
            shape::<UserMessage>(),
            Defined::Variant {
                at: "v2/ThreadItem",
                tag: "userMessage",
            },
        ),
        (
            shape::<ThreadStartedNotification>(),
            Defined::At("v2/ThreadStartedNotification"),
        ),
        (shape::<StartedThread>(), Defined::At("v2/Thread")),
        (shape::<Emitted>(), Defined::At(SERVER_NOTIFICATIONS)),
        (
            shape::<ItemStarted>(),
            Defined::At("v2/ItemStartedNotification"),
        ),
        (
            shape::<CommandExecution>(),
            Defined::Variant {
                at: "v2/ThreadItem",
                tag: "commandExecution",
            },
        ),
        (
            shape::<FileChange>(),
            Defined::Variant {
                at: "v2/ThreadItem",
                tag: "fileChange",
            },
        ),
        (
            shape::<FileUpdateChange>(),
            Defined::At("v2/FileUpdateChange"),
        ),
        (
            shape::<PatchChangeKind>(),
            Defined::Variant {
                at: "v2/PatchChangeKind",
                tag: "add",
            },
        ),
        (
            shape::<PatchChangeKind>(),
            Defined::Variant {
                at: "v2/PatchChangeKind",
                tag: "delete",
            },
        ),
        (
            shape::<PatchChangeKind>(),
            Defined::Variant {
                at: "v2/PatchChangeKind",
                tag: "update",
            },
        ),
        (
            shape::<McpToolCall>(),
            Defined::Variant {
                at: "v2/ThreadItem",
                tag: "mcpToolCall",
            },
        ),
        (
            shape::<McpToolCallResult>(),
            Defined::At("v2/McpToolCallResult"),
        ),
        (
            shape::<McpToolCallError>(),
            Defined::At("v2/McpToolCallError"),
        ),
        (
            shape::<DynamicToolCall>(),
            Defined::Variant {
                at: "v2/ThreadItem",
                tag: "dynamicToolCall",
            },
        ),
        (
            shape::<CollabToolCall>(),
            Defined::Variant {
                at: "v2/ThreadItem",
                tag: "collabAgentToolCall",
            },
        ),
        (
            shape::<CollabAgentState>(),
            Defined::At("v2/CollabAgentState"),
        ),
        (
            shape::<WebSearch>(),
            Defined::Variant {
                at: "v2/ThreadItem",
                tag: "webSearch",
            },
        ),
        (
            shape::<PageAction>(),
            Defined::Variant {
                at: "v2/WebSearchAction",
                tag: "findInPage",
            },
        ),
        (
            shape::<ImageView>(),
            Defined::Variant {
                at: "v2/ThreadItem",
                tag: "imageView",
            },
        ),
        (
            shape::<Reasoning>(),
            Defined::Variant {
                at: "v2/ThreadItem",
                tag: "reasoning",
            },
        ),
        (
            shape::<CommandApproval>(),
            Defined::At("CommandExecutionRequestApprovalResponse"),
        ),
        (
            shape::<FileChangeApproval>(),
            Defined::At("FileChangeRequestApprovalResponse"),
        ),
        (
            shape::<PermissionsRequest>(),
            Defined::At("PermissionsRequestApprovalParams"),
        ),
        (
            shape::<PermissionsGrant>(),
            Defined::At("PermissionsRequestApprovalResponse"),
        ),
        (
            shape::<Review>(),
            Defined::At("ExecCommandApprovalResponse"),
        ),
        (shape::<Review>(), Defined::At("ApplyPatchApprovalResponse")),
        (
            shape::<Elicitation>(),
            Defined::At("McpServerElicitationRequestResponse"),
        ),
    ]
}

/// Each enumeration's values, as serde reads them, and where the schema
/// defines them.
fn enums() -> Vec<(Shape, Defined)> {
    vec![
        (shape::<ApprovalPolicy>(), Defined::At("v2/AskForApproval")),
        (shape::<SandboxMode>(), Defined::At("v2/SandboxMode")),
        (shape::<TurnStatus>(), Defined::At("v2/TurnStatus")),
        (
            shape::<ExecutionStatus>(),
            Defined::At("v2/CommandExecutionStatus"),
        ),
        (
            shape::<ExecutionStatus>(),
            Defined::At("v2/PatchApplyStatus"),
        ),
        (shape::<ToolStatus>(), Defined::At("v2/McpToolCallStatus")),
        (
            shape::<ToolStatus>(),
            Defined::At("v2/DynamicToolCallStatus"),
        ),
        (shape::<CollabTool>(), Defined::At("v2/CollabAgentTool")),
        (
            shape::<CollabStatus>(),
            Defined::At("v2/CollabAgentToolCallStatus"),
        ),
        (
            shape::<CollabAgentStatus>(),
            Defined::At("v2/CollabAgentStatus"),
        ),
        (
            Shape {
                name: "TRANSIENT_ERRORS",
                names: &TRANSIENT_ERRORS,
            },
            Defined::At("v2/CodexErrorInfo"),
        ),
        (
            Shape {
                name: "USAGE_LIMIT_EXCEEDED",
                names: &[USAGE_LIMIT_EXCEEDED],
            },
            Defined::At("v2/CodexErrorInfo"),
        ),
        (
            shape::<CommandDecision>(),
            Defined::At("CommandExecutionApprovalDecision"),
        ),
        (
            shape::<FileChangeDecision>(),
            Defined::At("FileChangeApprovalDecision"),
        ),
        (shape::<GrantScope>(), Defined::At("PermissionGrantScope")),
        (shape::<ReviewDecision>(), Defined::At("ReviewDecision")),
        (
            shape::<ElicitationAction>(),
            Defined::At("McpServerElicitationAction"),
        ),
    ]
}

/// Where the protocol, as `schema` defines it, differs from these types,
/// each difference said in a line: a method it lacks or whose params it
/// defines elsewhere, a field it does not define, a value it does not
/// list, or an error info's HTTP status it does not carry. `schema` is the bundle `codex app-server generate-json-schema`
/// writes, `codex_app_server_protocol.schemas.json`. A catch-all value,
/// such as [`TurnStatus::Unknown`], is not looked for.
pub fn drift(schema: &Value) -> Vec<String> {
    let mut drifts = vec![];
    for (name, list, params) in METHODS {
        match method_params(schema, list, name) {
            Listed::Not => drifts.push(format!("{list} has no method `{name}`")),
            Listed::Taking(defined) if defined.as_deref() != params => drifts.push(format!(
                "`{name}` takes {}, not {}",
                defined.as_deref().unwrap_or("no params"),
                params.unwrap_or("no params"),
            )),
            Listed::Taking(_) => {}
        }
    }
    for (shape, defined) in structs() {
        let Some(properties) = properties(schema, defined) else {
            drifts.push(format!("{} is not defined at {defined}", shape.name));
            continue;
        };
        for field in shape.names {
            if !properties.contains_key(*field) {
                drifts.push(format!(
                    "{defined} has no field `{field}`, which {} reads",
                    shape.name
                ));
            }
        }
    }
    for (shape, defined) in enums() {
        let Some(definition) = definition(schema, defined) else {
            drifts.push(format!("{} is not defined at {defined}", shape.name));
            continue;
        };
        let mut listed = vec![];
        values(schema, definition, &mut listed);
        for value in shape.names.iter().filter(|value| **value != CATCH_ALL) {
            if !listed.contains(value) {
                drifts.push(format!(
                    "{defined} has no value `{value}`, which {} reads",
                    shape.name
                ));
            }
        }
    }
    drifts.extend(status_drift(schema));
    drifts
}

/// The error infos of [`TRANSIENT_ERRORS`] that `schema` defines as objects
/// but without the field [`HTTP_STATUS`], which
/// [`TurnError::is_transient`] reads, each said in a line.
fn status_drift(schema: &Value) -> Vec<String> {
    let at = "v2/CodexErrorInfo";
    let alternatives = defined_at(schema, at)
        .and_then(|infos| infos["anyOf"].as_array())
        .into_iter()
        .flatten();
    alternatives
        .filter_map(|alternative| {
            let [member] = alternative["required"].as_array()?.as_slice() else {
                return None;
            };
            let info = member.as_str()?;
            let fields = alternative["properties"][info]["properties"].as_object();
            (TRANSIENT_ERRORS.contains(&info)
                && !fields.is_some_and(|fields| fields.contains_key(HTTP_STATUS)))
            .then(|| {
                format!(
                    "{at} has no field `{HTTP_STATUS}` in `{info}`, which TRANSIENT_ERRORS reads"
                )
            })
        })
        .collect()
}

/// The name each catch-all variant here is given, which reads every value
/// the others do not.
const CATCH_ALL: &str = "unknown";

/// The definition at `path` under `definitions`, such as `v2/Turn`.
fn defined_at<'a>(schema: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('/')
        .try_fold(&schema["definitions"], |node, part| node.get(part))
}

/// The definition that `node` refers to, or `node` itself.
fn resolved<'a>(schema: &'a Value, node: &'a Value) -> Option<&'a Value> {
    match node["$ref"].as_str() {
        Some(reference) => defined_at(schema, reference.strip_prefix("#/definitions/")?),
        None => Some(node),
    }
}

fn definition(schema: &Value, defined: Defined) -> Option<&Value> {
    match defined {
        Defined::At(at) => defined_at(schema, at),
        Defined::Variant { at, tag } => defined_at(schema, at)?["oneOf"]
            .as_array()?
            .iter()
            .filter_map(|alternative| resolved(schema, alternative))
            .find(|alternative| {
                let tagged = &alternative["properties"]["type"];
                tagged["enum"]
                    .as_array()
                    .is_some_and(|tags| tags.iter().any(|named| named == tag))
                    || tagged["const"] == tag
            }),
    }
}

fn properties(schema: &Value, defined: Defined) -> Option<&serde_json::Map<String, Value>> {
    definition(schema, defined)?["properties"].as_object()
}

/// The values `node` lists, in `enum`s and `const`s and as the one member
/// of an object alternative, through its alternatives and references.
fn values<'a>(schema: &'a Value, node: &'a Value, listed: &mut Vec<&'a str>) {
    let Some(node) = resolved(schema, node) else {
        return;
    };
    listed.extend(
        node["enum"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    );
    listed.extend(node["const"].as_str());
    if node["type"] == "object"
        && let Some([member]) = node["required"].as_array().map(Vec::as_slice)
    {
        listed.extend(member.as_str());
    }
    for alternatives in ["oneOf", "anyOf", "allOf"] {
        for alternative in node[alternatives].as_array().into_iter().flatten() {
            values(schema, alternative, listed);
        }
    }
}

/// Whether a list of methods holds a method, and the definition of its
/// params, `None` where it takes none.
enum Listed {
    Not,
    Taking(Option<String>),
}

/// Whether the schema's list `list` holds `method`, and the definition of
/// its params, which it may take or leave out.
fn method_params(schema: &Value, list: &str, method: &str) -> Listed {
    let message = defined_at(schema, list)
        .and_then(|listed| listed["oneOf"].as_array())
        .into_iter()
        .flatten()
        .find(|message| {
            message["properties"]["method"]["enum"]
                .as_array()
                .is_some_and(|methods| methods.iter().any(|named| named == method))
        });
    match message {
        None => Listed::Not,
        Some(message) => {
            let params = &message["properties"]["params"];
            let optional = params["anyOf"].as_array().into_iter().flatten();
            Listed::Taking(
                std::iter::once(params)
                    .chain(optional)
                    .find_map(|params| params["$ref"].as_str())
                    .and_then(|reference| reference.strip_prefix("#/definitions/"))
                    .map(str::to_string),
            )
        }
    }
}

/// A type's name, and the names serde reads its fields or values by.
struct Shape {
    name: &'static str,
    names: &'static [&'static str],
}

/// The shape of `T`, as its derived `Deserialize` tells a deserializer.
fn shape<'de, T: Deserialize<'de>>() -> Shape {
    let mut told = None;
    let _ = T::deserialize(Asking(&mut told));
    told.expect("a derived struct or enum tells its fields or variants")
}

/// A deserializer that reads nothing, and keeps what a type tells it of its
/// fields or variants.
struct Asking<'a>(&'a mut Option<Shape>);

#[derive(Debug)]
struct Asked;

impl std::fmt::Display for Asked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("asked for its shape")
    }
}

impl std::error::Error for Asked {}

impl de::Error for Asked {
    fn custom<T: std::fmt::Display>(_: T) -> Asked {
        Asked
    }
}

impl<'de> Deserializer<'de> for Asking<'_> {
    type Error = Asked;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Asked> {
        Err(Asked)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Asked> {
        *self.0 = Some(Shape {
            name,
            names: fields,
        });
        Err(Asked)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Asked> {
        *self.0 = Some(Shape {
            name,
            names: variants,
        });
        Err(Asked)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map identifier ignored_any
    }
}
