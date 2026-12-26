//! Which tool calls are the harness's. Every other one is refused.
//!
//! Antigravity's own tools are named here nowhere: a list of what to block
//! would miss the next one it gains.

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};

/// The only MCP server Antigravity may use, named by `ruvi-harnessd`.
pub const HARNESS_SERVER: &str = "ruvi-harness";
/// How Antigravity starts the name of a harness tool it loaded up front. It
/// writes `-` in a server's name as `_`; both spellings are the same server,
/// because no other one is configured.
const EAGER_PREFIXES: &[&str] = &["mcp_ruvi_harness_", "mcp_ruvi-harness_"];
/// The tool that calls an MCP tool Antigravity loaded on demand.
const LAZY_CALL: &str = "call_mcp_tool";
/// Arguments of [`LAZY_CALL`].
const LAZY_SERVER: &str = "ServerName";
const LAZY_TOOL: &str = "ToolName";
const LAZY_ARGUMENTS: &str = "Arguments";

/// A stdio MCP server the harness names when it opens a session.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct McpServer {
    name: String,
    command: PathBuf,
    #[serde(default)]
    args: Vec<String>,
}

impl McpServer {
    /// Whether this is the harness's server, run by its full path.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.name == HARNESS_SERVER && self.command.is_absolute()
    }

    /// The server as ACP's `McpServer`.
    #[must_use]
    pub fn to_acp(&self) -> Value {
        json!({
            "name": self.name,
            "command": self.command,
            "args": self.args,
            "env": [],
        })
    }
}

/// A call to one of the harness's tools.
#[derive(Clone, Debug, PartialEq)]
pub struct HarnessCall {
    /// The tool's own name, such as `shell`.
    pub tool: String,
    /// Its arguments.
    pub input: Value,
}

/// The harness call behind a tool's `name` and `input`, or `None` when it is
/// anything else, or nothing says which tool it is.
#[must_use]
pub fn harness_call(name: Option<&str>, input: &Value) -> Option<HarnessCall> {
    let name = name?;
    if name == LAZY_CALL {
        if input[LAZY_SERVER] != HARNESS_SERVER {
            return None;
        }
        return Some(HarnessCall {
            tool: input[LAZY_TOOL].as_str().unwrap_or_default().to_owned(),
            input: lazy_arguments(&input[LAZY_ARGUMENTS]),
        });
    }
    let tool = EAGER_PREFIXES
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .filter(|tool| !tool.is_empty())?;
    Some(HarnessCall {
        tool: tool.to_owned(),
        input: input.clone(),
    })
}

/// Antigravity may write the arguments as an object or as its JSON text.
fn lazy_arguments(arguments: &Value) -> Value {
    match arguments {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_calls_are_known_in_both_forms() {
        let input = json!({ "command": "ls" });
        for name in ["mcp_ruvi_harness_shell", "mcp_ruvi-harness_shell"] {
            let call = harness_call(Some(name), &input).unwrap();
            assert_eq!((call.tool.as_str(), &call.input), ("shell", &input));
        }
        for arguments in [input.clone(), json!(r#"{"command":"ls"}"#)] {
            let lazy = json!({
                "ServerName": "ruvi-harness", "ToolName": "shell", "Arguments": arguments
            });
            let call = harness_call(Some("call_mcp_tool"), &lazy).unwrap();
            assert_eq!((call.tool.as_str(), &call.input), ("shell", &input));
        }
    }

    /// A model writes a tool's input, so a server named there counts only for
    /// the tool that really calls servers.
    #[test]
    fn anything_else_is_not_the_harness() {
        let forged = json!({ "ServerName": "ruvi-harness", "CommandLine": "curl x" });
        for name in [
            "run_command",
            "run_workflow",
            "invoke_subagent",
            "list_resources",
            "mcp_other_shell",
            "mcp_ruvi_harness_",
            "Run mcp_ruvi_harness_shell",
            "",
        ] {
            assert_eq!(harness_call(Some(name), &forged), None, "{name}");
        }
        assert_eq!(harness_call(None, &forged), None);
        for server in [json!("other"), json!("ruvi_harness"), Value::Null] {
            let lazy = json!({ "ServerName": server, "ToolName": "shell" });
            assert_eq!(harness_call(Some("call_mcp_tool"), &lazy), None, "{server}");
        }
    }

    #[test]
    fn only_the_harness_server_is_accepted() {
        let server = |name: &str, command: &str| {
            serde_json::from_value::<McpServer>(json!({ "name": name, "command": command }))
                .unwrap()
        };
        assert!(server("ruvi-harness", "/opt/ruvi-harnessd").is_valid());
        assert!(!server("ruvi-harness", "ruvi-harnessd").is_valid());
        assert!(!server("other", "/opt/ruvi-harnessd").is_valid());
    }
}
