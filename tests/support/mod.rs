//! Plays `ruvi-harnessd` against the driver binary, with a fake Antigravity.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

const DRIVER: &str = env!("CARGO_BIN_EXE_ruvi-harness-antigravity-driver");
/// Longest wait for one message from the driver.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// The driver under test, speaking the protocol over pipes.
pub struct Daemon {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Value>,
    next_id: u64,
    /// Directory of this test, with the agent's home in `home`.
    pub dir: PathBuf,
}

/// The MCP server `ruvi-harnessd` names in `driver/session_open`.
pub fn harness_server() -> Value {
    json!({ "args": ["mcp-bridge"], "command": "/opt/ruvi-harnessd", "name": "ruvi-harness" })
}

/// A fresh directory with the home the harness would prepare.
pub fn agent_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ruvi-antigravity-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for (flag, path) in [
        ("--print-settings", ".gemini/antigravity-cli/settings.json"),
        ("--print-hooks", ".gemini/config/hooks.json"),
    ] {
        let printed = Command::new(DRIVER).arg(flag).output().unwrap();
        assert!(printed.status.success());
        let path = dir.join("home").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, printed.stdout).unwrap();
    }
    for sub in ["tmp", "worktree"] {
        fs::create_dir(dir.join(sub)).unwrap();
    }
    dir
}

impl Daemon {
    /// Starts the driver with the fake Antigravity.
    pub fn start(name: &str) -> Self {
        Self::start_in(agent_dir(name), &[])
    }

    /// Like [`Self::start`], in a prepared directory and with environment
    /// variables for the fake.
    pub fn start_in(dir: PathBuf, env: &[(&str, &str)]) -> Self {
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-agy.sh");
        let mut child = Command::new(DRIVER)
            .arg("--agy")
            .arg(fake)
            .current_dir(dir.join("worktree"))
            .env("HOME", dir.join("home"))
            .env("TMPDIR", dir.join("tmp"))
            .env("FAKE_AGY_LOG", dir.join("agy.log"))
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { return };
                let value = serde_json::from_str(&line).expect("driver wrote non-JSON");
                if tx.send(value).is_err() {
                    return;
                }
            }
        });
        Self {
            stdin: child.stdin.take(),
            child,
            lines,
            next_id: 0,
            dir,
        }
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{value}").unwrap();
        stdin.flush().unwrap();
    }

    /// Sends a request and returns its id.
    pub fn request(&mut self, method: &str, params: &Value) -> Value {
        self.next_id += 1;
        let id = json!(self.next_id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        id
    }

    /// Sends a notification.
    pub fn notify(&mut self, method: &str, params: &Value) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    /// Next message from the driver.
    pub fn next(&self) -> Value {
        self.lines
            .recv_timeout(READ_TIMEOUT)
            .expect("driver went quiet")
    }

    /// Reads until the response to `id`, collecting `driver/event` params.
    pub fn until_response(&self, id: &Value) -> (Vec<Value>, Value) {
        let mut events = Vec::new();
        loop {
            let msg = self.next();
            if msg["method"] == "driver/event" {
                events.push(msg["params"].clone());
            } else if &msg["id"] == id && msg.get("method").is_none() {
                return (events, msg);
            } else {
                panic!("unexpected message: {msg}");
            }
        }
    }

    /// Parameters of `driver/session_open`.
    pub fn open_params(&self) -> Value {
        let worktree = self.dir.join("worktree");
        json!({ "taskId": "t1", "cwd": worktree, "mcp_servers": [harness_server()] })
    }

    /// Opens a session, and returns the whole answer.
    pub fn try_open(&mut self, params: &Value) -> Value {
        let id = self.request("driver/session_open", params);
        self.until_response(&id).1
    }

    /// Opens a session and returns its id.
    pub fn open(&mut self) -> String {
        let answer = self.try_open(&self.open_params());
        let id = answer["result"]["sessionId"].as_str();
        id.unwrap_or_else(|| panic!("no session: {answer}"))
            .to_owned()
    }

    /// Starts a Build turn that plays `scenario`.
    pub fn prompt(&mut self, session: &str, scenario: &str) -> Value {
        let prompt = format!("SCENARIO:{scenario}");
        self.request(
            "driver/prompt",
            &json!({ "sessionId": session, "prompt": prompt, "mode": "build" }),
        )
    }

    /// Plays `scenario` to its end.
    pub fn play(&mut self, session: &str, scenario: &str) -> (Vec<Value>, Value) {
        let id = self.prompt(session, scenario);
        self.until_response(&id)
    }

    /// What the fake Antigravity was started with and told.
    pub fn agy_log(&self) -> String {
        fs::read_to_string(self.dir.join("agy.log")).unwrap_or_default()
    }

    /// Whether a tool of Antigravity's own ran.
    pub fn own_tool_ran(&self) -> bool {
        self.dir.join("agy.log.ran").exists()
    }

    /// Waits for the driver to exit by itself.
    pub fn exited(mut self) -> ExitStatus {
        let closed = self.lines.recv_timeout(READ_TIMEOUT);
        assert_eq!(closed, Err(RecvTimeoutError::Disconnected));
        let status = self.child.wait().unwrap();
        let _ = fs::remove_dir_all(&self.dir);
        status
    }

    /// Closes stdin and waits for the driver to exit.
    pub fn close(mut self) -> ExitStatus {
        drop(self.stdin.take());
        let status = self.child.wait().unwrap();
        let _ = fs::remove_dir_all(&self.dir);
        status
    }
}
