use std::path::Path;

use super::*;

fn server() -> McpServer {
    serde_json::from_value(json!({
        "name": "ruvi-harness", "command": "/opt/ruvi-harnessd", "args": ["mcp-bridge"]
    }))
    .unwrap()
}

#[test]
fn a_session_gets_only_the_harness_server() {
    let params = session_params(Path::new("/tmp/empty"), &server(), None);
    assert_eq!(params["cwd"], "/tmp/empty");
    assert_eq!(
        params["mcpServers"],
        json!([{
            "name": "ruvi-harness", "command": "/opt/ruvi-harnessd",
            "args": ["mcp-bridge"], "env": []
        }])
    );
    assert!(params.get("sessionId").is_none());
    let resumed = session_params(Path::new("/tmp/empty"), &server(), Some("s1"));
    assert_eq!(resumed["sessionId"], "s1");
}

#[test]
fn never_picks_an_always_option() {
    let params = json!({ "options": [
        { "optionId": "a", "kind": "allow_always" },
        { "optionId": "b", "kind": "allow_once" },
        { "optionId": "c", "kind": "reject_always" },
    ] });
    let allowed = permission_result(&params, Decision::AllowOnce);
    assert_eq!(allowed["outcome"]["optionId"], "b");
    // No `reject_once` here: cancelled, which refuses too.
    let refused = permission_result(&params, Decision::RejectOnce);
    assert_eq!(refused, json!({ "outcome": { "outcome": "cancelled" } }));
}

#[test]
fn finds_options_alone_and_in_groups() {
    let answer = json!({ "configOptions": [
        { "id": "mode", "currentValue": "auto", "options": [{ "value": "default" }] },
        { "id": "model", "options": [{ "group": "g", "options": [{ "value": "flash" }] }] },
    ] });
    let mode = config_option(&answer, MODE_OPTION).unwrap();
    assert!(offers(mode, "default") && !offers(mode, "flash"));
    assert!(offers(
        config_option(&answer, MODEL_OPTION).unwrap(),
        "flash"
    ));
    assert_eq!(config_option(&answer, "other"), None);
    assert_eq!(config_option(&json!({}), MODE_OPTION), None);
}

#[test]
fn reads_updates() {
    let read = |update: Value| read_update(&json!({ "sessionId": "s", "update": update }));
    let text = json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": "hi" } });
    assert_eq!(read(text), Update::Text("hi".into()));
    let call = json!({
        "sessionUpdate": "tool_call_update", "toolCallId": "1", "status": "completed",
        "title": "Run mcp_ruvi_harness_shell", "name": "run_command",
        "rawInput": { "CommandLine": "ls" }
    });
    let Update::Call(call) = read(call) else {
        panic!("not a call");
    };
    assert_eq!(call.name.as_deref(), Some("run_command"));
    assert_eq!(call.status, CallStatus::Completed);
    assert_eq!(read(json!({ "sessionUpdate": "new_thing" })), Update::Other);
}

#[test]
fn a_backend_error_is_the_last_line() {
    let quota = backend_error(
        "Hello\n\n⚠ RESOURCE_EXHAUSTED (code 429): Limit reached\n",
        "p",
    );
    let Some(BackendError::Quota(quota)) = quota else {
        panic!("{quota:?}");
    };
    assert_eq!(quota.http_status, Some(429));
    assert!(quota.reason.contains("Limit reached"));
    assert!(matches!(
        backend_error("⚠ UNAVAILABLE (code 503): try later", "p"),
        Some(BackendError::Other(_))
    ));
    for text in [
        "",
        "⚠ careful",
        "⚠ RESOURCE_EXHAUSTED (code 429): x\nmore text",
        "⚠ Note (code 429): a sentence",
        "RESOURCE_EXHAUSTED (code 429): x",
    ] {
        assert_eq!(backend_error(text, "p"), None, "{text}");
    }
}

#[test]
fn an_rpc_error_about_quota_is_a_limit() {
    let error = |text: &str| rpc_error(&json!({ "code": -32603, "message": text }), "p");
    assert!(matches!(
        error("RESOURCE_EXHAUSTED: quota"),
        BackendError::Quota(_)
    ));
    assert_eq!(
        error("Authentication required"),
        BackendError::Other("Authentication required".into())
    );
}

#[test]
fn usage_is_unknown_when_missing() {
    let answer = json!({ "stopReason": "end_turn", "usage": {
        "inputTokens": 10, "outputTokens": 3, "cachedReadTokens": 5, "thoughtTokens": 2
    } });
    let expected = AgentEvent::Usage {
        input_tokens: 15,
        cached_input_tokens: Some(5),
        output_tokens: 5,
    };
    assert_eq!(usage(&answer), Some(expected));
    assert_eq!(usage(&json!({ "stopReason": "end_turn" })), None);
}

#[test]
fn summaries_are_one_short_line() {
    let long = "é".repeat(MAX_SUMMARY_CHARS + 1);
    let summary = summarize(&json!({ "command": format!("a\nb{long}") }));
    assert!(summary.starts_with("a b") && summary.ends_with('…'));
    assert_eq!(summary.chars().count(), MAX_SUMMARY_CHARS + 1);
    assert_eq!(summarize(&Value::Null), "");
}
