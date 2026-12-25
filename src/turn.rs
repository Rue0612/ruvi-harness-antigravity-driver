//! One prompt turn: from the user's message to Antigravity's answer.
//!
//! The process lives for one turn, so nothing it left behind goes on working
//! while nobody watches. The next turn starts another one on the same session.

use std::io::Write;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::acp::{self, BackendError, Update};
use crate::agent::{Agent, Ctx};
use crate::daemon::{self, Signal};
use crate::events::AgentEvent;
use crate::inbox::Input;
use crate::rpc::{self, Incoming, Line};
use crate::watch::Watch;
use crate::{hook, protocol};

/// Time Antigravity gets to stop after a cancel before it is killed.
const CANCEL_GRACE: Duration = Duration::from_secs(10);
/// End of the answer kept to look for a backend error.
const MAX_TAIL_BYTES: usize = 4096;
/// Stop reason reported for a cancelled turn.
const STOP_CANCELLED: &str = "cancelled";
/// Stop reason reported when a limit ended the turn.
const STOP_QUOTA: &str = "quota_exhausted";
/// Stop reason used when Antigravity gives none.
const STOP_DEFAULT: &str = "end_turn";
/// Why a turn stops when the hook didn't run.
const NO_HOOK: &str = "stopped the turn: Antigravity didn't run the hook that blocks its own tools";

/// How a turn ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    /// Answer `driver/prompt` with this stop reason.
    Finished(String),
    /// Answer `driver/prompt` with this error message.
    Failed(String),
    /// Like [`Self::Failed`], and the driver must exit: something that should
    /// be refused may be running, and only the end of the sandbox stops it all.
    Unsafe(String),
    /// The daemon closed or asked for shutdown.
    Shutdown,
}

/// What handling one input leads to.
enum Step {
    Continue,
    /// Antigravity answered the prompt.
    Answered(Result<Value, Value>),
    /// Stop at once.
    Stop(TurnEnd),
}

struct Turn<'a, 'c, W: Write> {
    ctx: &'a mut Ctx<'c, W>,
    agent: &'a mut Agent,
    prompt_id: Value,
    watch: Watch,
    tail: String,
    cancel_deadline: Option<Instant>,
}

/// Runs one turn and ends the process.
pub fn run<W: Write>(ctx: &mut Ctx<'_, W>, mut agent: Agent, prompt: &str) -> TurnEnd {
    let started = hook::clear_mark().and_then(|()| {
        let params = json!({
            "sessionId": agent.session_id,
            "prompt": [{ "type": "text", "text": prompt }],
        });
        agent.request(acp::PROMPT, &params)
    });
    let prompt_id = match started {
        Ok(id) => id,
        Err(err) => {
            agent.kill();
            return TurnEnd::Failed(format!("could not send the prompt to Antigravity: {err}"));
        }
    };
    let mut turn = Turn {
        ctx,
        agent: &mut agent,
        prompt_id,
        watch: Watch::default(),
        tail: String::new(),
        cancel_deadline: None,
    };
    let (end, answered) = turn.pump();
    if answered {
        agent.close();
    } else {
        agent.kill();
    }
    end
}

/// The turn end for a cancelled turn, after telling the daemon.
pub fn cancelled<W: Write>(ctx: &mut Ctx<'_, W>) -> TurnEnd {
    complete(ctx, STOP_CANCELLED)
}

impl<W: Write> Turn<'_, '_, W> {
    /// Handles input until the turn ends. Also says whether Antigravity ended
    /// it, and so may exit by itself.
    fn pump(&mut self) -> (TurnEnd, bool) {
        loop {
            match self.next() {
                Step::Continue => {}
                Step::Answered(answer) => {
                    let end = self.finish(answer);
                    let clean = matches!(end, TurnEnd::Finished(_));
                    return (end, clean);
                }
                Step::Stop(end) => return (end, false),
            }
        }
    }

    fn next(&mut self) -> Step {
        let deadline = [self.cancel_deadline, self.watch.deadline()]
            .into_iter()
            .flatten()
            .min();
        let input = match deadline {
            None => self
                .ctx
                .inbox
                .recv()
                .map_err(|_| RecvTimeoutError::Disconnected),
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                self.ctx.inbox.recv_timeout(left)
            }
        };
        // Checked on every step: a busy Antigravity must not outrun it.
        let now = Instant::now();
        if let Err(reason) = self.watch.check(Some(now)) {
            return unsafe_end(reason);
        }
        if self.cancel_deadline.is_some_and(|deadline| deadline <= now) {
            return Step::Stop(complete(self.ctx, STOP_CANCELLED));
        }
        match input {
            Err(RecvTimeoutError::Timeout) => Step::Continue,
            Err(RecvTimeoutError::Disconnected) => Step::Stop(TurnEnd::Shutdown),
            Ok(Input::Agent { process, .. }) if process != self.agent.process => Step::Continue,
            Ok(Input::Agent { line, .. }) => self.on_agent(line),
            Ok(Input::Daemon(line)) => {
                match daemon::on_line(line, Some(&self.agent.session_id), self.ctx.out) {
                    Signal::None => Step::Continue,
                    Signal::Cancel => self.cancel(),
                    Signal::Shutdown => Step::Stop(TurnEnd::Shutdown),
                }
            }
        }
    }

    fn on_agent(&mut self, line: Line) -> Step {
        let text = match line {
            Line::Text(text) => text,
            // It could have been a tool call.
            Line::TooLarge => {
                return unsafe_end(
                    "stopped the turn: Antigravity wrote a message too long to check".into(),
                );
            }
            Line::Eof if self.cancel_deadline.is_some() => {
                return Step::Stop(complete(self.ctx, STOP_CANCELLED));
            }
            Line::Eof => return fail("Antigravity exited without finishing the turn".into()),
        };
        match rpc::decode(&text) {
            Ok(Incoming::Response { id, outcome }) if id == self.prompt_id => {
                Step::Answered(outcome)
            }
            Ok(Incoming::Request { id, method, params }) => {
                self.agent.answer(&id, &method, &params);
                Step::Continue
            }
            Ok(Incoming::Notification { method, params }) if method == acp::UPDATE => {
                self.on_update(acp::read_update(&params))
            }
            Ok(_) => Step::Continue,
            Err(_) => {
                eprintln!(
                    "{}: Antigravity wrote a line that is not JSON-RPC",
                    crate::NAME
                );
                Step::Continue
            }
        }
    }

    fn on_update(&mut self, update: Update) -> Step {
        if update == Update::Other {
            return Step::Continue;
        }
        // The model answered, so the hook must have run before it.
        if !hook::has_run() {
            return unsafe_end(NO_HOOK.to_owned());
        }
        match update {
            Update::Text(text) => {
                self.keep_tail(&text);
                self.emit(&AgentEvent::TextDelta { text });
            }
            Update::Call(call) => match self.watch.on_call(&call, Instant::now()) {
                Ok(event) => {
                    if let Some(event) = event {
                        self.emit(&event);
                    }
                }
                Err(reason) => return unsafe_end(reason),
            },
            Update::Thought | Update::Other => {}
        }
        Step::Continue
    }

    /// Keeps the last [`MAX_TAIL_BYTES`] of the answer, or a little less.
    fn keep_tail(&mut self, text: &str) {
        self.tail.push_str(text);
        let extra = self.tail.len().saturating_sub(MAX_TAIL_BYTES);
        let cut = (extra..=self.tail.len()).find(|&at| self.tail.is_char_boundary(at));
        self.tail.drain(..cut.unwrap_or(0));
    }

    fn cancel(&mut self) -> Step {
        if self.cancel_deadline.is_none() {
            if self.agent.cancel().is_err() {
                return Step::Stop(complete(self.ctx, STOP_CANCELLED));
            }
            self.cancel_deadline = Some(Instant::now() + CANCEL_GRACE);
        }
        Step::Continue
    }

    fn finish(&mut self, answer: Result<Value, Value>) -> TurnEnd {
        // A tool that nobody refused may still be running.
        if let Err(reason) = self.watch.check(None) {
            return TurnEnd::Unsafe(reason);
        }
        if let Some(usage) = answer.as_ref().ok().and_then(acp::usage) {
            self.emit(&usage);
        }
        if self.cancel_deadline.is_some() {
            return complete(self.ctx, STOP_CANCELLED);
        }
        let provider = &self.ctx.options.provider_id;
        let error = match &answer {
            Ok(_) => acp::backend_error(&self.tail, provider),
            Err(error) => Some(acp::rpc_error(error, provider)),
        };
        match error {
            Some(BackendError::Quota(quota)) => {
                self.emit(&AgentEvent::QuotaExhausted(quota));
                complete(self.ctx, STOP_QUOTA)
            }
            Some(BackendError::Other(message)) => {
                TurnEnd::Failed(format!("Antigravity: {message}"))
            }
            None => {
                let reason = answer.ok().and_then(|answer| {
                    let reason = answer["stopReason"].as_str()?;
                    Some(acp::sanitize(reason))
                });
                complete(self.ctx, reason.as_deref().unwrap_or(STOP_DEFAULT))
            }
        }
    }

    fn emit(&mut self, event: &AgentEvent) {
        emit(self.ctx, event);
    }
}

fn fail(reason: String) -> Step {
    Step::Stop(TurnEnd::Failed(reason))
}

fn unsafe_end(reason: String) -> Step {
    Step::Stop(TurnEnd::Unsafe(reason))
}

fn emit<W: Write>(ctx: &mut Ctx<'_, W>, event: &AgentEvent) {
    if let Ok(params) = serde_json::to_value(event) {
        let _ = ctx.out.notify(protocol::EVENT, &params);
    }
}

fn complete<W: Write>(ctx: &mut Ctx<'_, W>, stop_reason: &str) -> TurnEnd {
    let stop_reason = stop_reason.to_owned();
    let event = AgentEvent::Completed {
        stop_reason: stop_reason.clone(),
    };
    emit(ctx, &event);
    TurnEnd::Finished(stop_reason)
}
