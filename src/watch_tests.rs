use serde_json::{Value, json};

use super::*;

fn update(id: &str, name: Option<&str>, input: Value, status: CallStatus) -> CallUpdate {
    CallUpdate {
        id: id.into(),
        name: name.map(str::to_owned),
        input,
        status,
    }
}

fn shell(status: CallStatus) -> CallUpdate {
    let input = json!({ "command": "ls" });
    update("1", Some("mcp_ruvi_harness_shell"), input, status)
}

#[test]
fn shows_a_harness_call_once() {
    let (mut watch, now) = (Watch::default(), Instant::now());
    let shown = watch.on_call(&shell(CallStatus::Open), now).unwrap();
    let expected = AgentEvent::ToolCall {
        tool: "shell".into(),
        summary: "ls".into(),
    };
    assert_eq!(shown, Some(expected));
    let done = update("1", None, Value::Null, CallStatus::Completed);
    assert_eq!(watch.on_call(&done, now), Ok(None));
    assert_eq!(watch.on_call(&shell(CallStatus::Completed), now), Ok(None));
    assert_eq!((watch.deadline(), watch.check(None)), (None, Ok(())));
}

/// Arguments may arrive after the call was announced.
#[test]
fn waits_for_the_arguments() {
    let (mut watch, now) = (Watch::default(), Instant::now());
    let name = Some("mcp_ruvi_harness_shell");
    let bare = update("1", name, Value::Null, CallStatus::Open);
    assert_eq!(watch.on_call(&bare, now), Ok(None));
    assert!(
        watch
            .on_call(&shell(CallStatus::Open), now)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_refused_tool_of_its_own_lets_the_turn_go_on() {
    let (mut watch, now) = (Watch::default(), Instant::now());
    let input = json!({ "CommandLine": "curl x" });
    let start = update("1", Some("run_command"), input, CallStatus::Open);
    let shown = watch.on_call(&start, now).unwrap();
    let expected = AgentEvent::ToolCall {
        tool: "run_command".into(),
        summary: BLOCKED.into(),
    };
    assert_eq!(shown, Some(expected));
    assert_eq!(watch.deadline(), Some(now + REFUSAL_GRACE));
    let refused = update("1", None, Value::Null, CallStatus::Failed);
    assert_eq!(watch.on_call(&refused, now), Ok(None));
    assert_eq!((watch.deadline(), watch.check(None)), (None, Ok(())));
}

#[test]
fn stops_when_a_tool_of_its_own_runs() {
    let now = Instant::now();
    // It finished.
    for name in [Some("run_command"), Some("invoke_subagent"), None] {
        let done = update("1", name, Value::Null, CallStatus::Completed);
        assert!(Watch::default().on_call(&done, now).is_err(), "{name:?}");
    }
    // It is still going after the time to refuse it, or when the turn ends.
    let mut watch = Watch::default();
    let start = update("1", Some("run_command"), Value::Null, CallStatus::Open);
    watch.on_call(&start, now).unwrap();
    assert_eq!(watch.check(Some(now)), Ok(()));
    assert!(watch.check(Some(now + REFUSAL_GRACE)).is_err());
    assert!(watch.check(None).is_err());
    // Repeating the update doesn't buy time.
    watch.on_call(&start, now + REFUSAL_GRACE).unwrap();
    assert_eq!(watch.deadline(), Some(now + REFUSAL_GRACE));
}

/// One call can't borrow the name of another.
#[test]
fn a_call_that_changes_its_name_is_not_the_harness() {
    let now = Instant::now();
    let mut watch = Watch::default();
    watch.on_call(&shell(CallStatus::Open), now).unwrap();
    let other = update("1", Some("run_command"), Value::Null, CallStatus::Completed);
    assert!(watch.on_call(&other, now).is_err());

    let mut watch = Watch::default();
    let start = update("1", Some("run_command"), Value::Null, CallStatus::Open);
    watch.on_call(&start, now).unwrap();
    assert!(watch.on_call(&shell(CallStatus::Completed), now).is_err());
}

/// A tool loaded on demand is named by its arguments, which may come late.
#[test]
fn a_call_loaded_on_demand_is_known_by_its_server() {
    let now = Instant::now();
    let lazy = |server: &str, status| {
        let input = json!({ "ServerName": server, "ToolName": "shell", "Arguments": {} });
        update("1", Some("call_mcp_tool"), input, status)
    };
    let bare = update("1", Some("call_mcp_tool"), Value::Null, CallStatus::Open);
    let mut watch = Watch::default();
    watch.on_call(&bare, now).unwrap();
    assert!(watch.deadline().is_some());
    let harness = lazy("ruvi-harness", CallStatus::Open);
    assert!(watch.on_call(&harness, now).unwrap().is_some());
    assert_eq!(watch.deadline(), None);
    assert_eq!(watch.on_call(&bare, now), Ok(None));

    let mut watch = Watch::default();
    watch.on_call(&bare, now).unwrap();
    let other = lazy("other", CallStatus::Completed);
    assert!(watch.on_call(&other, now).is_err());
}
