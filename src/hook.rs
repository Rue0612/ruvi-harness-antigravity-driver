//! The hook Antigravity runs before each tool and each model call.
//!
//! `ruvi-harness-antigravity-driver hook` reads the event on stdin and answers
//! on stdout: only the harness's tools go on. Since 1.5.25 Antigravity lets a
//! tool through when its hook crashes or is missing, so before each model call
//! the hook also leaves a mark, and the driver stops a turn without one.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::tools;

/// Argument that makes the driver act as the hook.
pub const COMMAND: &str = "hook";
/// Time Antigravity gives the hook.
pub const TIMEOUT_SECS: u64 = 10;
/// Event before a tool runs.
pub const BEFORE_TOOL: &str = "PreToolUse";
/// Event before the model is called.
pub const BEFORE_MODEL: &str = "PreInvocation";
/// Largest event read. A longer one is refused.
const MAX_EVENT_BYTES: u64 = 16 * 1024 * 1024;
/// File in the temporary directory that shows the hook ran.
const MARK: &str = "ruvi-antigravity-hook-ran";
/// What the model reads when a tool of its own is refused.
const REFUSED: &str = "blocked by ruvi-harness: use only the tools of the ruvi-harness MCP server";

/// Serves one event. It never fails: what it can't read is refused.
pub fn run(input: impl Read, mut output: impl Write) {
    let mut text = String::new();
    let read = input.take(MAX_EVENT_BYTES).read_to_string(&mut text);
    let event = match read {
        Ok(_) => serde_json::from_str(&text).unwrap_or(Value::Null),
        Err(_) => Value::Null,
    };
    if event["hookEventName"] == BEFORE_MODEL {
        // Without the mark the driver stops the turn, so an error needs no
        // answer of its own.
        let _ = fs::write(mark(), "");
        let _ = write!(output, "{{}}");
        return;
    }
    let _ = write!(output, "{}", decide(&event["toolCall"]));
}

/// The answer to a tool call.
fn decide(call: &Value) -> Value {
    match tools::harness_call(call["name"].as_str(), &call["args"]) {
        // Not `auto_approve`: the settings still have their say.
        Some(_) => json!({ "decision": "allow" }),
        None => json!({ "decision": "deny", "reason": REFUSED }),
    }
}

fn mark() -> PathBuf {
    std::env::temp_dir().join(MARK)
}

/// Removes the mark of an earlier turn.
pub fn clear_mark() -> io::Result<()> {
    remove(&mark())
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Whether the hook ran since [`clear_mark`].
#[must_use]
pub fn has_run() -> bool {
    mark().is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(event: &str) -> Value {
        let mut output = Vec::new();
        run(event.as_bytes(), &mut output);
        serde_json::from_slice(&output).unwrap()
    }

    #[test]
    fn lets_only_the_harness_through() {
        let event = json!({
            "hookEventName": BEFORE_TOOL,
            "toolCall": { "name": "mcp_ruvi_harness_shell", "args": { "command": "ls" } },
        });
        assert_eq!(answer(&event.to_string()), json!({ "decision": "allow" }));
        for name in ["run_command", "write_file", "invoke_subagent", "new_tool"] {
            let event = json!({ "hookEventName": BEFORE_TOOL, "toolCall": { "name": name } });
            assert_eq!(answer(&event.to_string())["decision"], "deny", "{name}");
        }
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        for event in ["", "not json", "[]", "{}", r#"{"toolCall":7}"#] {
            assert_eq!(answer(event)["decision"], "deny", "{event}");
        }
    }
}
