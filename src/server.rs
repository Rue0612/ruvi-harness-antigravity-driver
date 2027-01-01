//! The driver's main loop: serves `driver/*` requests from `ruvi-harnessd`.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SyncSender};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent::{self, Agent, Ctx, OpenError, Opening};
use crate::inbox::Input;
use crate::models;
use crate::options::Options;
use crate::rpc::{self, DecodeError, Incoming, Line, Outbox, codes};
use crate::tools::McpServer;
use crate::turn::{self, TurnEnd};
use crate::{NAME, protocol};

/// Longest session id accepted from the daemon.
const MAX_SESSION_ID_BYTES: usize = 128;
/// Put before the user's message in a Plan turn. The harness is what refuses
/// changes then; this only saves the model a try.
const PLAN_NOTE: &str = "[Plan mode: read and plan only. Nothing can be changed in this turn.]\n\n";

/// A session the daemon opened.
struct Session {
    model: Option<String>,
    server: McpServer,
    /// `TaskCapsule` text to put before the first prompt.
    capsule_context: Option<String>,
    /// The process that opened it, until its first turn.
    agent: Option<Agent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitializeParams {
    protocol_version: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionOpenParams {
    /// The worktree. Antigravity is never told about it.
    cwd: PathBuf,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    resume_session_id: Option<String>,
    #[serde(default)]
    capsule_context: Option<String>,
    /// The daemon writes this one in snake case.
    #[serde(default, rename = "mcp_servers")]
    servers: Vec<McpServer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptParams {
    session_id: String,
    prompt: String,
    mode: PromptMode,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum PromptMode {
    Plan,
    Build,
}

/// Whether the loop should keep going after a message.
enum Flow {
    Continue,
    Exit,
}

/// The driver state.
pub struct Driver<W: Write> {
    options: Options,
    out: Outbox<W>,
    inbox: Receiver<Input>,
    inbox_tx: SyncSender<Input>,
    sessions: HashMap<String, Session>,
}

impl<W: Write> Driver<W> {
    /// Creates a driver writing to `out` and reading from `inbox`, whose
    /// sender the daemon reader thread already holds a clone of.
    pub fn new(
        options: Options,
        out: W,
        inbox: Receiver<Input>,
        inbox_tx: SyncSender<Input>,
    ) -> Self {
        Self {
            options,
            out: Outbox::new(out),
            inbox,
            inbox_tx,
            sessions: HashMap::new(),
        }
    }

    /// Serves until the daemon closes stdin or sends `driver/shutdown`.
    pub fn run(mut self) {
        while let Ok(input) = self.inbox.recv() {
            let text = match input {
                Input::Agent { process, line } => {
                    if matches!(self.on_idle_agent(process, &line), Flow::Exit) {
                        break;
                    }
                    continue;
                }
                Input::Daemon(Ok(Line::Text(text))) => text,
                Input::Daemon(Ok(Line::TooLarge)) => continue,
                Input::Daemon(Ok(Line::Eof) | Err(_)) => break,
            };
            if matches!(self.on_line(&text), Flow::Exit) {
                break;
            }
        }
        for session in self.sessions.into_values() {
            if let Some(agent) = session.agent {
                agent.kill();
            }
        }
    }

    /// Handles output of a process that waits for its first turn. One that
    /// closed is replaced in that turn. One that works unasked ends the driver.
    fn on_idle_agent(&mut self, process: u64, line: &Line) -> Flow {
        let mut sessions = self.sessions.values_mut();
        let Some(slot) = sessions.find_map(|session| {
            let agent = &mut session.agent;
            let found = agent.as_ref().is_some_and(|a| a.process == process);
            found.then_some(agent)
        }) else {
            return Flow::Continue;
        };
        let works = match line {
            Line::Eof => {
                if let Some(agent) = slot.take() {
                    agent.kill();
                }
                false
            }
            Line::TooLarge => true,
            Line::Text(text) => match rpc::decode(text) {
                Ok(Incoming::Request { .. }) => true,
                Ok(Incoming::Notification { method, params }) => agent::works(&method, &params),
                Ok(Incoming::Response { .. }) | Err(_) => false,
            },
        };
        if works {
            eprintln!("{NAME}: stopping, because Antigravity worked while nobody asked it to");
            return Flow::Exit;
        }
        Flow::Continue
    }

    fn on_line(&mut self, text: &str) -> Flow {
        match rpc::decode(text) {
            Ok(Incoming::Request { id, method, params }) => self.on_request(&id, &method, params),
            Ok(Incoming::Notification { method, .. }) if method == protocol::SHUTDOWN => Flow::Exit,
            // A cancel with no turn running.
            Ok(Incoming::Notification { .. } | Incoming::Response { .. }) => Flow::Continue,
            Err(DecodeError::Parse(msg)) => {
                self.reply_error(&Value::Null, codes::PARSE_ERROR, &msg)
            }
            Err(DecodeError::Invalid(msg)) => {
                self.reply_error(&Value::Null, codes::INVALID_REQUEST, &msg)
            }
        }
    }

    fn on_request(&mut self, id: &Value, method: &str, params: Value) -> Flow {
        let answer = match method {
            protocol::INITIALIZE => parse(params).and_then(|p| self.initialize(&p)),
            protocol::SESSION_OPEN => match parse(params) {
                Ok(p) => return self.session_open(id, p),
                Err(err) => Err(err),
            },
            protocol::PROMPT => match parse(params) {
                Ok(p) => return self.prompt(id, &p),
                Err(err) => Err(err),
            },
            protocol::FORK => Err((
                codes::METHOD_NOT_FOUND,
                "this driver does not fork sessions".into(),
            )),
            _ => Err((
                codes::METHOD_NOT_FOUND,
                format!("unknown method `{method}`"),
            )),
        };
        match answer {
            Ok(result) => {
                let _ = self.out.respond(id, &result);
                Flow::Continue
            }
            Err((code, message)) => self.reply_error(id, code, &message),
        }
    }

    fn initialize(&self, params: &InitializeParams) -> Result<Value, (i64, String)> {
        let ours = protocol::PROTOCOL_VERSION;
        if params.protocol_version != ours {
            let message = format!(
                "protocol version {} (this driver speaks {ours})",
                params.protocol_version
            );
            return Err((codes::INVALID_PARAMS, message));
        }
        let version =
            agent::check_version(&self.options).map_err(|err| (codes::AGENT_ERROR, err))?;
        eprintln!("{NAME}: using Antigravity CLI {version}");
        // A list that can't be had doesn't keep the agent from working.
        let models = models::list(&self.options).unwrap_or_else(|err| {
            eprintln!("{NAME}: {err}");
            Vec::new()
        });
        Ok(json!({
            "protocolVersion": ours,
            "models": models,
            "supportsFork": false,
            "supportsRollback": false,
            "supportsQuotaSignals": true,
        }))
    }

    fn session_open(&mut self, id: &Value, params: SessionOpenParams) -> Flow {
        let server = match check_open(&params) {
            Ok(server) => server.clone(),
            Err(message) => return self.reply_error(id, codes::INVALID_PARAMS, message),
        };
        let opening = Opening {
            server: &server,
            model: params.model.as_deref(),
            resume: params.resume_session_id.as_deref(),
        };
        let agent = match Agent::open(&mut self.ctx(), &opening) {
            Ok(agent) => agent,
            Err(OpenError::Shutdown) => return Flow::Exit,
            Err(OpenError::Cancelled) => {
                return self.reply_error(id, codes::AGENT_ERROR, "cancelled");
            }
            Err(OpenError::Failed(message)) => {
                return self.reply_error(id, codes::AGENT_ERROR, &message);
            }
            Err(OpenError::Unsafe(message)) => {
                self.reply_error(id, codes::AGENT_ERROR, &message);
                return Flow::Exit;
            }
        };
        let session_id = agent.session_id.clone();
        let session = Session {
            model: params.model,
            server,
            capsule_context: params.capsule_context.filter(|c| !c.trim().is_empty()),
            agent: Some(agent),
        };
        if let Some(old) = self.sessions.insert(session_id.clone(), session)
            && let Some(agent) = old.agent
        {
            agent.kill();
        }
        let _ = self.out.respond(id, &json!({ "sessionId": session_id }));
        Flow::Continue
    }

    fn prompt(&mut self, id: &Value, params: &PromptParams) -> Flow {
        let Some(mut session) = self.sessions.remove(&params.session_id) else {
            return self.reply_error(id, codes::INVALID_PARAMS, "unknown sessionId");
        };
        let end = self.run_turn(&mut session, params);
        self.sessions.insert(params.session_id.clone(), session);
        match end {
            TurnEnd::Finished(stop_reason) => {
                let _ = self.out.respond(id, &json!({ "stopReason": stop_reason }));
                Flow::Continue
            }
            TurnEnd::Failed(message) => self.reply_error(id, codes::AGENT_ERROR, &message),
            TurnEnd::Unsafe(message) => {
                self.reply_error(id, codes::AGENT_ERROR, &message);
                Flow::Exit
            }
            TurnEnd::Shutdown => Flow::Exit,
        }
    }

    fn run_turn(&mut self, session: &mut Session, params: &PromptParams) -> TurnEnd {
        let mut ctx = self.ctx();
        let opening = Opening {
            server: &session.server,
            model: session.model.as_deref(),
            resume: Some(&params.session_id),
        };
        let ready = session
            .agent
            .take()
            .map_or_else(|| Agent::open(&mut ctx, &opening), Ok);
        let agent = match ready {
            Ok(agent) => agent,
            Err(OpenError::Shutdown) => return TurnEnd::Shutdown,
            Err(OpenError::Cancelled) => return turn::cancelled(&mut ctx),
            Err(OpenError::Failed(message)) => return TurnEnd::Failed(message),
            Err(OpenError::Unsafe(message)) => return TurnEnd::Unsafe(message),
        };
        let mut prompt = String::new();
        if params.mode == PromptMode::Plan {
            prompt.push_str(PLAN_NOTE);
        }
        if let Some(context) = session.capsule_context.take() {
            prompt.push_str(&context);
            prompt.push_str("\n\n");
        }
        prompt.push_str(&params.prompt);
        turn::run(&mut ctx, agent, &prompt)
    }

    const fn ctx(&mut self) -> Ctx<'_, W> {
        Ctx {
            options: &self.options,
            out: &mut self.out,
            inbox: &self.inbox,
            inbox_tx: &self.inbox_tx,
        }
    }

    fn reply_error(&mut self, id: &Value, code: i64, message: &str) -> Flow {
        let _ = self.out.respond_error(id, code, message);
        Flow::Continue
    }
}

/// Checks what the daemon asks for, and gives the harness's MCP server.
fn check_open(params: &SessionOpenParams) -> Result<&McpServer, &'static str> {
    if !params.cwd.is_dir() {
        return Err("cwd is not a directory");
    }
    if params.model.as_deref().is_some_and(str::is_empty) {
        return Err("model must not be empty");
    }
    if let Some(id) = &params.resume_session_id
        && !is_session_id(id)
    {
        return Err("resumeSessionId is not a session id");
    }
    match params.servers.as_slice() {
        [server] if server.is_valid() => Ok(server),
        _ => Err("the harness's own MCP server is needed, and no other"),
    }
}

fn is_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_SESSION_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn parse<T: for<'de> Deserialize<'de>>(params: Value) -> Result<T, (i64, String)> {
    serde_json::from_value(params).map_err(|err| (codes::INVALID_PARAMS, err.to_string()))
}
