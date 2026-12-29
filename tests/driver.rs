//! End-to-end tests: the driver binary against a scripted fake Antigravity.
//!
//! Each test plays the daemon's side of `ruvi-harness-driver` v1 and checks
//! what reaches the daemon and what reaches Antigravity.

mod support;

use std::fs;

use serde_json::{Value, json};
use support::{Daemon, agent_dir};

fn error(response: &Value) -> &str {
    response["error"]["message"].as_str().unwrap_or_default()
}

#[test]
fn initialize_checks_the_version() {
    let mut daemon = Daemon::start("init");
    let id = daemon.request("driver/initialize", &json!({ "protocolVersion": 1 }));
    let (_, response) = daemon.until_response(&id);
    assert_eq!(response["result"]["supportsQuotaSignals"], true);
    let id = daemon.request("driver/initialize", &json!({ "protocolVersion": 2 }));
    assert_eq!(daemon.until_response(&id).1["error"]["code"], -32602);
    assert!(daemon.close().success());

    for version in ["1.6.3", "nightly", ""] {
        let dir = agent_dir("old");
        let mut daemon = Daemon::start_in(dir, &[("FAKE_AGY_VERSION", version)]);
        let id = daemon.request("driver/initialize", &json!({ "protocolVersion": 1 }));
        let (_, response) = daemon.until_response(&id);
        assert!(error(&response).contains("1.6.4"), "{version}: {response}");
        assert!(daemon.close().success());
    }
}

/// Only an account lists models, so without one there are none to tell.
#[test]
fn a_lent_login_lists_the_models_of_its_account() {
    let initialize = |daemon: &mut Daemon| {
        let id = daemon.request("driver/initialize", &json!({ "protocolVersion": 1 }));
        daemon.until_response(&id).1["result"]["models"].clone()
    };
    let mut daemon = Daemon::start("no-models");
    assert_eq!(initialize(&mut daemon), json!([]));
    assert!(!daemon.agy_log().contains("start models"));
    assert!(daemon.close().success());

    let dir = agent_dir("models");
    let lent = dir.join("home/.gemini/agy-login");
    fs::create_dir_all(&lent).unwrap();
    fs::write(lent.join("antigravity-oauth-token-unified"), "a login").unwrap();
    let mut daemon = Daemon::start_in(dir, &[]);
    assert_eq!(
        initialize(&mut daemon),
        json!([
            { "id": "flash-3.8-high", "label": "Flash 3.8 (High)" },
            { "id": "pro-3.8-low", "label": "Pro 3.8 (Low)" },
        ])
    );
    // The session still opens after it.
    daemon.open();
    assert!(daemon.close().success());
}

/// A turn streams text, usage and completion. The next one goes on with the
/// session in a new process.
#[test]
fn turns_stream_events_and_resume() {
    let mut daemon = Daemon::start("text");
    let session = daemon.open();
    for _ in 0..2 {
        let (events, response) = daemon.play(&session, "text");
        assert_eq!(response["result"], json!({ "stopReason": "end_turn" }));
        assert_eq!(
            events,
            [
                json!({ "type": "text_delta", "text": "hello" }),
                json!({ "type": "usage", "input_tokens": 3, "output_tokens": 4 }),
                json!({ "type": "completed", "stop_reason": "end_turn" }),
            ]
        );
    }
    let log = daemon.agy_log();
    assert_eq!(log.matches("start acp --disable-telemetry").count(), 2);
    assert_eq!(log.matches("session/new").count(), 1);
    assert_eq!(log.matches("session/resume").count(), 1);
    assert!(daemon.close().success());
}

/// Antigravity runs a repository's own hooks, so nothing tells it where the
/// worktree is.
#[test]
fn antigravity_never_learns_the_worktree() {
    let mut daemon = Daemon::start("worktree");
    let session = daemon.open();
    daemon.play(&session, "text");
    daemon.play(&session, "text");
    let log = daemon.agy_log();
    assert!(log.contains("tmp/ruvi-antigravity-empty"), "{log}");
    assert!(!log.contains("/worktree"), "{log}");
    assert!(daemon.close().success());
}

#[test]
fn harness_tools_run_without_a_second_question() {
    let mut daemon = Daemon::start("harness");
    let session = daemon.open();
    let (events, _) = daemon.play(&session, "harness");
    let call = json!({ "type": "tool_call", "tool": "shell", "summary": "ls" });
    assert_eq!(events[0], call);
    assert_eq!(events[1]["text"], "ran");
    let log = daemon.agy_log();
    assert!(log.contains(r#""optionId":"once""#), "{log}");
    assert!(daemon.close().success());
}

/// Its own tools are refused by the hook and, without it, by the driver.
#[test]
fn its_own_tools_are_refused() {
    let mut daemon = Daemon::start("own");
    let session = daemon.open();
    for scenario in ["own-tool", "broken-hook"] {
        let (events, response) = daemon.play(&session, scenario);
        assert_eq!(events[0]["tool"], "run_command", "{scenario}");
        assert_eq!(events[1]["text"], "refused", "{scenario}");
        assert_eq!(response["result"]["stopReason"], "end_turn", "{scenario}");
        assert!(!daemon.own_tool_ran(), "{scenario}");
    }
    assert!(daemon.close().success());
}

/// If every other layer fails, the turn stops. The driver exits too, so that
/// the sandbox ends with whatever the tool started.
#[test]
fn everything_stops_when_its_own_tools_are_not_refused() {
    for (scenario, reason) in [
        ("nothing-asks", "invoke_subagent"),
        ("silent-tool", "run_command"),
        ("unnamed-tool", "unnamed tool"),
        ("no-hook", "didn't run the hook"),
    ] {
        let mut daemon = Daemon::start(scenario);
        let session = daemon.open();
        let (_, response) = daemon.play(&session, scenario);
        assert!(error(&response).contains(reason), "{scenario}: {response}");
        assert!(daemon.exited().success());
    }
}

/// Nothing starts unless the home holds exactly the driver's own files.
#[test]
fn a_changed_home_keeps_antigravity_from_starting() {
    let settings = ".gemini/antigravity-cli/settings.json";
    let hooks = ".gemini/config/hooks.json";
    let servers = ".gemini/config/mcp_config.json";
    for (path, content) in [(settings, "{}"), (hooks, "{}"), (servers, "{}")] {
        let dir = agent_dir("home");
        fs::write(dir.join("home").join(path), content).unwrap();
        let mut daemon = Daemon::start_in(dir, &[]);
        let answer = daemon.try_open(&daemon.open_params());
        assert!(error(&answer).contains(path), "{answer}");
        assert_eq!(daemon.agy_log(), "");
        assert!(daemon.close().success());
    }
}

/// `auto` lets Antigravity approve its own calls.
#[test]
fn only_the_default_mode_is_accepted() {
    let auto = ("FAKE_AGY_MODE", "auto");
    let mut daemon = Daemon::start_in(agent_dir("auto"), &[auto]);
    daemon.open();
    assert!(daemon.agy_log().contains(r#""value":"default""#));
    assert!(daemon.close().success());

    let env = [auto, ("FAKE_AGY_STUBBORN", "1")];
    let mut daemon = Daemon::start_in(agent_dir("stubborn"), &env);
    let answer = daemon.try_open(&daemon.open_params());
    assert!(error(&answer).contains("mode"), "{answer}");
    assert!(daemon.close().success());
}

#[test]
fn the_model_is_set_or_the_session_fails() {
    let mut daemon = Daemon::start("model");
    let mut params = daemon.open_params();
    params["model"] = json!("pro");
    assert_eq!(daemon.try_open(&params)["result"]["sessionId"], "s1");
    assert!(daemon.agy_log().contains(r#""value":"pro""#));
    params["model"] = json!("nope");
    let answer = daemon.try_open(&params);
    assert!(error(&answer).contains("nope"), "{answer}");
    assert!(daemon.close().success());
}

/// It asks for no files or terminals from the driver.
#[test]
fn other_requests_are_refused() {
    let mut daemon = Daemon::start("files");
    let session = daemon.open();
    let (events, _) = daemon.play(&session, "wants-files");
    assert_eq!(events[0]["text"], "refused");
    assert!(daemon.close().success());
}

/// A process that uses a tool while nobody asked it anything ends the driver.
#[test]
fn an_agent_that_does_not_wait_ends_the_driver() {
    let env = [("FAKE_AGY_RESTLESS", "1")];
    let mut daemon = Daemon::start_in(agent_dir("restless"), &env);
    daemon.open();
    assert!(daemon.exited().success());
}

#[test]
fn cancel_ends_the_turn() {
    let mut daemon = Daemon::start("cancel");
    let session = daemon.open();
    for scenario in ["cancel", "stubborn-cancel"] {
        let id = daemon.prompt(&session, scenario);
        assert_eq!(daemon.next()["params"]["text"], "working");
        daemon.notify("driver/cancel", &json!({ "sessionId": session }));
        let (_, response) = daemon.until_response(&id);
        assert_eq!(response["result"]["stopReason"], "cancelled", "{scenario}");
    }
    assert!(daemon.close().success());
}

#[test]
fn a_reached_limit_becomes_a_quota_event() {
    let mut daemon = Daemon::start("quota");
    let session = daemon.open();
    let (events, response) = daemon.play(&session, "quota");
    assert_eq!(response["result"]["stopReason"], "quota_exhausted");
    let quota = events
        .iter()
        .find(|event| event["type"] == "quota_exhausted");
    assert_eq!(quota.unwrap()["provider_id"], "antigravity");
    assert!(daemon.close().success());
}

/// Errors and crashes answer the prompt, and the driver keeps serving.
#[test]
fn errors_answer_the_prompt() {
    let mut daemon = Daemon::start("errors");
    let session = daemon.open();
    for (scenario, message) in [
        ("backend-error", "Antigravity: UNAVAILABLE"),
        ("rpc-error", "Antigravity: Something broke"),
        ("crash", "without finishing"),
    ] {
        let (_, response) = daemon.play(&session, scenario);
        assert!(error(&response).contains(message), "{scenario}: {response}");
    }
    assert!(daemon.close().success());

    let env = [("FAKE_AGY_SIGNED_OUT", "1")];
    let mut daemon = Daemon::start_in(agent_dir("signed-out"), &env);
    let answer = daemon.try_open(&daemon.open_params());
    assert_eq!(error(&answer), "Antigravity: Authentication required");
    assert!(daemon.close().success());
}

/// Protocol misuse gets JSON-RPC errors instead of a crash.
#[test]
fn bad_requests_get_errors() {
    let mut daemon = Daemon::start("bad");
    let id = daemon.request("driver/unknown", &json!({}));
    assert_eq!(daemon.until_response(&id).1["error"]["code"], -32601);
    let (_, response) = daemon.play("nope", "text");
    assert_eq!(response["error"]["code"], -32602);
    let mut other = support::harness_server();
    other["name"] = json!("other");
    for (key, value) in [
        ("resumeSessionId", json!("../s1")),
        ("model", json!("")),
        ("cwd", json!("/nowhere")),
        ("mcp_servers", json!([])),
        ("mcp_servers", json!([other])),
        ("mcp_servers", json!([support::harness_server(), other])),
    ] {
        let mut params = daemon.open_params();
        params[key] = value;
        let answer = daemon.try_open(&params);
        assert_eq!(answer["error"]["code"], -32602, "{key}: {answer}");
    }
    assert_eq!(daemon.agy_log(), "");
    daemon.notify("driver/shutdown", &Value::Null);
    assert!(daemon.close().success());
}
