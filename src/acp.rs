//! The parts of the Agent Client Protocol (ACP) v1 the driver speaks with
//! `agy acp`.
//!
//! Unknown updates and fields are ignored: Antigravity adds some with each
//! release. What decides whether a tool may run is never guessed.

use serde_json::{Value, json};

use crate::events::{AgentEvent, QuotaExhausted};
use crate::tools::{HARNESS_SERVER, McpServer};

/// ACP version the driver speaks.
pub const PROTOCOL_VERSION: u64 = 1;

pub const INITIALIZE: &str = "initialize";
pub const SESSION_NEW: &str = "session/new";
pub const SESSION_RESUME: &str = "session/resume";
pub const SET_CONFIG_OPTION: &str = "session/set_config_option";
pub const PROMPT: &str = "session/prompt";
pub const CANCEL: &str = "session/cancel";
pub const UPDATE: &str = "session/update";
pub const REQUEST_PERMISSION: &str = "session/request_permission";

/// Session option that says how much Antigravity asks.
pub const MODE_OPTION: &str = "mode";
/// The only mode the driver accepts: every call is checked.
pub const DEFAULT_MODE: &str = "default";
/// Session option that picks the model.
pub const MODEL_OPTION: &str = "model";

/// Added to Antigravity's own instructions.
const GUIDANCE: &str = "You work through ruvi-harness. Your built-in tools are blocked, \
and so are subagents and workflows. Read, search, edit and run commands only with the tools \
of the ruvi-harness MCP server. Paths are relative to the root of the project, which is not \
your current directory. Start with the project's AGENTS.md, if it has one.";

/// Longest tool-call summary sent to the daemon, in characters.
const MAX_SUMMARY_CHARS: usize = 120;
/// Tool input fields tried, in order, to summarize a tool call.
const SUMMARY_FIELDS: &[&str] = &[
    "command",
    "path",
    "path_prefix",
    "subcommand",
    "query",
    "CommandLine",
    "Path",
    "Url",
];
/// How Antigravity starts the line that ends a turn with a backend error.
const NOTICE: &str = "⚠";
/// Separates the error's name from its status in that line.
const NOTICE_CODE: &str = " (code ";
/// HTTP status that means a rate or usage limit.
const HTTP_TOO_MANY_REQUESTS: u16 = 429;

/// Parameters of [`INITIALIZE`]: no files or terminals are offered.
#[must_use]
pub fn initialize_params() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "clientCapabilities": {
            "fs": { "readTextFile": false, "writeTextFile": false },
            "terminal": false,
        },
        "clientInfo": { "name": env!("CARGO_PKG_NAME"), "version": env!("CARGO_PKG_VERSION") },
    })
}

/// Parameters of [`SESSION_NEW`], or of [`SESSION_RESUME`] with an id.
#[must_use]
pub fn session_params(cwd: &std::path::Path, server: &McpServer, resume: Option<&str>) -> Value {
    let mut params = json!({
        "cwd": cwd,
        "mcpServers": [server.to_acp()],
        "_meta": {
            "antigravity": {
                "systemPrompt": { "append": GUIDANCE },
                // Loading tools on demand reads files, which is refused.
                "eagerMcpServers": [HARNESS_SERVER],
            },
        },
    });
    if let Some(id) = resume {
        params["sessionId"] = json!(id);
    }
    params
}

/// The session option `id` in an answer that lists them.
#[must_use]
pub fn config_option<'a>(answer: &'a Value, id: &str) -> Option<&'a Value> {
    answer["configOptions"]
        .as_array()?
        .iter()
        .find(|option| option["id"] == id)
}

/// Whether a select `option` offers `value`, alone or in a group.
#[must_use]
pub fn offers(option: &Value, value: &str) -> bool {
    let has = |list: &Value| {
        list.as_array()
            .is_some_and(|list| list.iter().any(|choice| choice["value"] == value))
    };
    has(&option["options"])
        || option["options"]
            .as_array()
            .is_some_and(|groups| groups.iter().any(|group| has(&group["options"])))
}

/// How the driver answers a permission question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// This call only.
    AllowOnce,
    /// This call only.
    RejectOnce,
}

/// The result for [`REQUEST_PERMISSION`]. Without a matching option, the call
/// is cancelled, which refuses it. Never picks an "always" option.
#[must_use]
pub fn permission_result(params: &Value, decision: Decision) -> Value {
    let kind = match decision {
        Decision::AllowOnce => "allow_once",
        Decision::RejectOnce => "reject_once",
    };
    let option = params["options"]
        .as_array()
        .and_then(|options| options.iter().find(|option| option["kind"] == kind))
        .and_then(|option| option["optionId"].as_str());
    match option {
        Some(id) => json!({ "outcome": { "outcome": "selected", "optionId": id } }),
        None => json!({ "outcome": { "outcome": "cancelled" } }),
    }
}

/// Where a tool call stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallStatus {
    /// Not finished, or not said.
    Open,
    /// It ran.
    Completed,
    /// It was refused or failed.
    Failed,
}

/// What an update says about a tool call.
#[derive(Clone, Debug, PartialEq)]
pub struct CallUpdate {
    /// The call's id.
    pub id: String,
    /// The tool's own name. The title is not one: a model can write it.
    pub name: Option<String>,
    /// Its arguments.
    pub input: Value,
    /// Where it stands.
    pub status: CallStatus,
}

/// One understood [`UPDATE`].
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// Text of the answer.
    Text(String),
    /// Thoughts, which are not shown.
    Thought,
    /// A tool call started or changed.
    Call(CallUpdate),
    /// Nothing the driver acts on.
    Other,
}

/// Reads the parameters of an [`UPDATE`].
#[must_use]
pub fn read_update(params: &Value) -> Update {
    let update = &params["update"];
    match update["sessionUpdate"].as_str() {
        Some("agent_message_chunk") => match update["content"]["text"].as_str() {
            Some(text) => Update::Text(text.to_owned()),
            None => Update::Other,
        },
        Some("agent_thought_chunk") => Update::Thought,
        Some("tool_call" | "tool_call_update") => Update::Call(read_call(update)),
        _ => Update::Other,
    }
}

/// Reads a tool call from an update or a permission question.
#[must_use]
pub fn read_call(call: &Value) -> CallUpdate {
    CallUpdate {
        id: call["toolCallId"].as_str().unwrap_or_default().to_owned(),
        name: call["name"].as_str().map(str::to_owned),
        input: call["rawInput"].clone(),
        status: match call["status"].as_str() {
            Some("completed") => CallStatus::Completed,
            Some("failed") => CallStatus::Failed,
            _ => CallStatus::Open,
        },
    }
}

/// The turn's token counts, when the answer to [`PROMPT`] has them.
#[must_use]
pub fn usage(answer: &Value) -> Option<AgentEvent> {
    let usage = &answer["usage"];
    let tokens = |key: &str| usage[key].as_u64();
    let cached_input_tokens = tokens("cachedReadTokens");
    Some(AgentEvent::Usage {
        input_tokens: tokens("inputTokens")?
            + cached_input_tokens.unwrap_or(0)
            + tokens("cachedWriteTokens").unwrap_or(0),
        cached_input_tokens,
        output_tokens: tokens("outputTokens")? + tokens("thoughtTokens").unwrap_or(0),
    })
}

/// How a turn failed at Google's side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    /// The plan's limit was reached.
    Quota(QuotaExhausted),
    /// Anything else.
    Other(String),
}

/// The backend error Antigravity wrote as the last line of its answer, such as
/// `⚠ RESOURCE_EXHAUSTED (code 429): Quota reached`.
#[must_use]
pub fn backend_error(text: &str, provider_id: &str) -> Option<BackendError> {
    let line = text.trim_end().lines().next_back()?;
    let notice = line.trim_start().strip_prefix(NOTICE)?.trim_start();
    let (name, rest) = notice.split_once(NOTICE_CODE)?;
    let (code, _) = rest.split_once(')')?;
    let status: u16 = code.parse().ok()?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') {
        return None;
    }
    Some(classify(sanitize(notice), Some(status), provider_id))
}

/// The error an answer to [`PROMPT`] carries.
#[must_use]
pub fn rpc_error(error: &Value, provider_id: &str) -> BackendError {
    let message = sanitize(error["message"].as_str().unwrap_or("unknown error"));
    let lower = message.to_ascii_lowercase();
    let limit = ["resource_exhausted", "quota", "rate limit"]
        .iter()
        .any(|word| lower.contains(word));
    classify(
        message,
        limit.then_some(HTTP_TOO_MANY_REQUESTS),
        provider_id,
    )
}

fn classify(reason: String, status: Option<u16>, provider_id: &str) -> BackendError {
    if status == Some(HTTP_TOO_MANY_REQUESTS) {
        BackendError::Quota(QuotaExhausted {
            provider_id: provider_id.to_owned(),
            reason,
            retry_after_secs: None,
            http_status: status,
            recoverable: true,
        })
    } else {
        BackendError::Other(reason)
    }
}

/// A one-line summary of a tool call's input.
#[must_use]
pub fn summarize(input: &Value) -> String {
    SUMMARY_FIELDS
        .iter()
        .find_map(|key| input[key].as_str())
        .map(sanitize)
        .unwrap_or_default()
}

/// Replaces control characters with spaces and caps the length.
#[must_use]
pub fn sanitize(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars
        .by_ref()
        .take(MAX_SUMMARY_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

#[cfg(test)]
#[path = "acp_tests.rs"]
mod tests;
