//! One `agy acp` process, from its start to a session that is ready.

use std::io::Write;
use std::path::Path;
use std::process::{Child, ChildStdin};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::acp::{self, Decision, Update};
use crate::daemon::{self, Signal};
use crate::inbox::{self, Input};
use crate::options::Options;
use crate::rpc::{self, Incoming, Line, Outbox, codes};
use crate::tools::{self, McpServer};
use crate::{agy_cmd, home, hook, sign_in};

/// Longest wait for a session. The daemon allows 30 s for each call.
const OPEN_TIMEOUT: Duration = Duration::from_secs(25);
/// Longest wait for `agy --version`.
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);
/// Time Antigravity gets to exit by itself before it is killed.
const EXIT_GRACE: Duration = Duration::from_secs(5);
/// Poll step while waiting for the process to exit.
const EXIT_POLL: Duration = Duration::from_millis(20);

/// Numbers the processes, so late output of an old one is told apart.
static NEXT_PROCESS: AtomicU64 = AtomicU64::new(1);

/// The driver's pipes and settings.
pub struct Ctx<'a, W: Write> {
    /// Driver settings.
    pub options: &'a Options,
    /// Writer toward the daemon.
    pub out: &'a mut Outbox<W>,
    /// The driver's single input queue.
    pub inbox: &'a Receiver<Input>,
    /// Sender for Antigravity's reader thread.
    pub inbox_tx: &'a SyncSender<Input>,
}

/// Which session to open.
pub struct Opening<'a> {
    /// The harness's MCP server.
    pub server: &'a McpServer,
    /// Model to use instead of Antigravity's default.
    pub model: Option<&'a str>,
    /// Session to go on with.
    pub resume: Option<&'a str>,
}

/// Why there is no session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// It failed.
    Failed(String),
    /// It failed, and the driver must exit, as in
    /// [`TurnEnd::Unsafe`](crate::turn::TurnEnd::Unsafe).
    Unsafe(String),
    /// The daemon cancelled the turn that needed it.
    Cancelled,
    /// The daemon is going away.
    Shutdown,
}

/// A running Antigravity with one session.
pub struct Agent {
    /// Number of the process.
    pub process: u64,
    /// The session's id.
    pub session_id: String,
    child: Child,
    stdin: Option<Outbox<ChildStdin>>,
}

impl Agent {
    /// Starts Antigravity and opens a session, checking everything that keeps
    /// its own tools off.
    ///
    /// # Errors
    /// Why there is no session. The process is gone then.
    pub fn open<W: Write>(ctx: &mut Ctx<'_, W>, opening: &Opening<'_>) -> Result<Self, OpenError> {
        let cwd = prepare().map_err(OpenError::Failed)?;
        let mut child = agy_cmd::acp(ctx.options, &cwd)
            .spawn()
            .map_err(|err| OpenError::Failed(could_not_start(ctx.options, &err)))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err(OpenError::Failed(
                "Antigravity started without pipes".into(),
            ));
        };
        let process = NEXT_PROCESS.fetch_add(1, Ordering::Relaxed);
        inbox::spawn_agent_reader(stdout, ctx.inbox_tx.clone(), process);
        let mut agent = Self {
            process,
            session_id: opening.resume.unwrap_or_default().to_owned(),
            child,
            stdin: Some(Outbox::new(stdin)),
        };
        match agent.handshake(ctx, opening, &cwd) {
            Ok(()) => Ok(agent),
            Err(err) => {
                agent.kill();
                Err(err)
            }
        }
    }

    fn handshake<W: Write>(
        &mut self,
        ctx: &mut Ctx<'_, W>,
        opening: &Opening<'_>,
        cwd: &Path,
    ) -> Result<(), OpenError> {
        let deadline = Instant::now() + OPEN_TIMEOUT;
        let hello = self.call(ctx, acp::INITIALIZE, &acp::initialize_params(), deadline)?;
        if hello["protocolVersion"] != acp::PROTOCOL_VERSION {
            return failed("Antigravity speaks another version of ACP");
        }
        let method = match opening.resume {
            Some(_) => acp::SESSION_RESUME,
            None => acp::SESSION_NEW,
        };
        let params = acp::session_params(cwd, opening.server, opening.resume);
        let mut answer = self.call(ctx, method, &params, deadline)?;
        if opening.resume.is_none() {
            match answer["sessionId"].as_str() {
                Some(id) if !id.is_empty() => id.clone_into(&mut self.session_id),
                _ => return failed("Antigravity gave the session no id"),
            }
        }
        if let Some(model) = opening.model {
            answer = self.set_option(ctx, &answer, acp::MODEL_OPTION, model, deadline)?;
        }
        self.set_option(ctx, &answer, acp::MODE_OPTION, acp::DEFAULT_MODE, deadline)?;
        Ok(())
    }

    /// Sets a session option, if it isn't set yet, and checks that it is.
    fn set_option<W: Write>(
        &mut self,
        ctx: &mut Ctx<'_, W>,
        answer: &Value,
        id: &str,
        value: &str,
        deadline: Instant,
    ) -> Result<Value, OpenError> {
        let is_set = |answer: &Value| {
            acp::config_option(answer, id).is_some_and(|option| option["currentValue"] == value)
        };
        if is_set(answer) {
            return Ok(answer.clone());
        }
        if !acp::config_option(answer, id).is_some_and(|option| acp::offers(option, value)) {
            return failed(&format!("Antigravity doesn't offer the {id} `{value}`"));
        }
        let params = json!({ "sessionId": self.session_id, "configId": id, "value": value });
        let answer = self.call(ctx, acp::SET_CONFIG_OPTION, &params, deadline)?;
        if is_set(&answer) {
            Ok(answer)
        } else {
            failed(&format!("Antigravity didn't take the {id} `{value}`"))
        }
    }

    /// Calls a method and waits for its answer.
    fn call<W: Write>(
        &mut self,
        ctx: &mut Ctx<'_, W>,
        method: &str,
        params: &Value,
        deadline: Instant,
    ) -> Result<Value, OpenError> {
        let wanted = self
            .request(method, params)
            .map_err(|err| OpenError::Failed(format!("could not talk to Antigravity: {err}")))?;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let input = match ctx.inbox.recv_timeout(left) {
                Ok(input) => input,
                Err(RecvTimeoutError::Timeout) => {
                    return failed(&format!("Antigravity didn't answer `{method}` in time"));
                }
                Err(RecvTimeoutError::Disconnected) => return Err(OpenError::Shutdown),
            };
            let line = match input {
                Input::Daemon(line) => {
                    let session = Some(self.session_id.as_str()).filter(|id| !id.is_empty());
                    match daemon::on_line(line, session, ctx.out) {
                        Signal::None => continue,
                        Signal::Cancel => return Err(OpenError::Cancelled),
                        Signal::Shutdown => return Err(OpenError::Shutdown),
                    }
                }
                Input::Agent { process, .. } if process != self.process => continue,
                Input::Agent { line, .. } => line,
            };
            let text = match line {
                Line::Text(text) => text,
                Line::TooLarge => {
                    let message = "Antigravity wrote a message too long to check";
                    return Err(OpenError::Unsafe(message.into()));
                }
                Line::Eof => return failed("Antigravity closed while starting"),
            };
            match rpc::decode(&text) {
                Ok(Incoming::Response { id, outcome }) if id == wanted => {
                    return outcome.map_err(|error| {
                        let message = error["message"].as_str().unwrap_or("unknown error");
                        OpenError::Failed(format!("Antigravity: {}", acp::sanitize(message)))
                    });
                }
                Ok(Incoming::Request { id, method, params }) => {
                    self.answer(&id, &method, &params);
                }
                Ok(Incoming::Notification { method, params }) if works(&method, &params) => {
                    let message = "Antigravity used a tool before it was asked anything";
                    return Err(OpenError::Unsafe(message.into()));
                }
                Ok(_) | Err(_) => {}
            }
        }
    }

    /// Sends a request and returns its id.
    pub fn request(&mut self, method: &str, params: &Value) -> std::io::Result<Value> {
        match self.stdin.as_mut() {
            Some(stdin) => stdin.request(method, params),
            None => Err(std::io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// Asks Antigravity to stop the turn.
    pub fn cancel(&mut self) -> std::io::Result<()> {
        let params = json!({ "sessionId": self.session_id });
        match self.stdin.as_mut() {
            Some(stdin) => stdin.notify(acp::CANCEL, &params),
            None => Err(std::io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// Answers a request from Antigravity. The harness's tools go on, since
    /// the harness asks about them itself. Everything else is refused.
    pub fn answer(&mut self, id: &Value, method: &str, params: &Value) {
        let Some(stdin) = self.stdin.as_mut() else {
            return;
        };
        let _ = if method == acp::REQUEST_PERMISSION {
            let call = acp::read_call(&params["toolCall"]);
            let decision = match tools::harness_call(call.name.as_deref(), &call.input) {
                Some(_) => Decision::AllowOnce,
                None => Decision::RejectOnce,
            };
            stdin.respond(id, &acp::permission_result(params, decision))
        } else {
            stdin.respond_error(id, codes::METHOD_NOT_FOUND, "not offered by this driver")
        };
    }

    /// Lets Antigravity exit, and kills it if it lingers.
    pub fn close(mut self) {
        self.stdin = None;
        let give_up = Instant::now() + EXIT_GRACE;
        while matches!(self.child.try_wait(), Ok(None)) {
            if Instant::now() >= give_up {
                self.kill();
                return;
            }
            std::thread::sleep(EXIT_POLL);
        }
    }

    /// Kills Antigravity.
    pub fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Whether a notification says that Antigravity works.
#[must_use]
pub fn works(method: &str, params: &Value) -> bool {
    method == acp::UPDATE && matches!(acp::read_update(params), Update::Call(_))
}

fn failed<T>(message: &str) -> Result<T, OpenError> {
    Err(OpenError::Failed(message.to_owned()))
}

/// Why `agy` didn't start.
pub fn could_not_start(options: &Options, err: &std::io::Error) -> String {
    let agy = options.agy.to_string_lossy();
    format!("could not start Antigravity `{agy}`: {err}")
}

/// Checks the home and gives the empty directory to work in.
///
/// # Errors
/// The home isn't the one the harness made, or can't be prepared.
pub fn prepare() -> Result<std::path::PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let driver = std::env::current_exe().map_err(|err| format!("own path: {err}"))?;
    home::check(Path::new(&home), &driver)?;
    home::clear(Path::new(&home))?;
    sign_in::lend(Path::new(&home))?;
    hook::clear_mark().map_err(|err| format!("hook mark: {err}"))?;
    agy_cmd::empty_dir(&std::env::temp_dir())
}

/// Checks that the installed Antigravity is new enough, and gives what it says
/// about its version.
///
/// # Errors
/// It is missing, too old, or doesn't say.
pub fn check_version(options: &Options) -> Result<String, String> {
    let cwd = agy_cmd::empty_dir(&std::env::temp_dir())?;
    let mut child = agy_cmd::version(options, &cwd)
        .spawn()
        .map_err(|err| could_not_start(options, &err))?;
    let (tx, rx) = std::sync::mpsc::sync_channel(inbox::MAX_PENDING_RPC_FRAMES);
    if let Some(stdout) = child.stdout.take() {
        inbox::spawn_agent_reader(stdout, tx, 0);
    }
    let first = rx.recv_timeout(VERSION_TIMEOUT);
    drop(rx);
    let _ = child.kill();
    let _ = child.wait();
    let said = match first {
        Ok(Input::Agent {
            line: Line::Text(text),
            ..
        }) => acp::sanitize(text.trim()),
        _ => String::new(),
    };
    if agy_cmd::is_supported(&said) {
        return Ok(said);
    }
    let [major, minor, patch] = agy_cmd::MIN_VERSION;
    Err(format!(
        "Antigravity CLI {major}.{minor}.{patch} or later is needed, and this one says `{said}` \
         (run `agy update`)"
    ))
}
