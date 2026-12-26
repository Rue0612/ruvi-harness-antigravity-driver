//! Watches Antigravity's tool calls during a turn.
//!
//! The settings and the hook should refuse every tool of Antigravity's own.
//! This is what notices when one runs anyway: the turn then ends and the
//! process is killed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::acp::{self, CallStatus, CallUpdate};
use crate::events::AgentEvent;
use crate::hook;
use crate::tools;

/// Longest a tool of Antigravity's own may stay unrefused: the hook's time,
/// and some to spare.
const REFUSAL_GRACE: Duration = Duration::from_secs(hook::TIMEOUT_SECS + 5);
/// Summary shown for a tool of Antigravity's own.
const BLOCKED: &str = "blocked: only the harness's tools may run";
/// Name shown when Antigravity doesn't say which tool it is.
const UNNAMED: &str = "unnamed tool";

/// What is known about one call.
enum Call {
    /// The harness's.
    Harness { name: String, shown: bool },
    /// Antigravity's own, which must be refused by `deadline`.
    Own { name: String, deadline: Instant },
    /// Antigravity's own, and refused.
    Refused,
}

/// The calls of one turn.
#[derive(Default)]
pub struct Watch {
    calls: HashMap<String, Call>,
}

impl Watch {
    /// Takes in an update, and gives the event to show, if any.
    ///
    /// # Errors
    /// Why the turn must stop: a tool of Antigravity's own ran.
    pub fn on_call(
        &mut self,
        update: &CallUpdate,
        now: Instant,
    ) -> Result<Option<AgentEvent>, String> {
        let harness = tools::harness_call(update.name.as_deref(), &update.input);
        let trusted = match self.calls.get(&update.id) {
            None => harness.is_some(),
            // Later updates may leave out the name or the arguments, but not
            // change what the call is.
            Some(Call::Harness { name, .. }) => match &update.name {
                None => true,
                Some(new) => harness.is_some() || (new == name && update.input.is_null()),
            },
            // A call announced without the arguments that say it's the
            // harness's.
            Some(Call::Own { name, .. }) => {
                harness.is_some() && update.name.as_deref() == Some(name)
            }
            Some(Call::Refused) => false,
        };
        if trusted {
            return Ok(self.on_harness(update, harness.as_ref()));
        }
        self.on_own(update, now)
    }

    fn on_harness(
        &mut self,
        update: &CallUpdate,
        call: Option<&tools::HarnessCall>,
    ) -> Option<AgentEvent> {
        let (name, shown) = match self.calls.remove(&update.id) {
            Some(Call::Harness { name, shown }) => (name, shown),
            _ => (update.name.clone().unwrap_or_default(), false),
        };
        let event = call.filter(|_| !shown).and_then(show);
        let shown = shown || event.is_some();
        self.calls
            .insert(update.id.clone(), Call::Harness { name, shown });
        event
    }

    fn on_own(&mut self, update: &CallUpdate, now: Instant) -> Result<Option<AgentEvent>, String> {
        let said = update.name.as_deref().unwrap_or(UNNAMED);
        let (name, deadline, first) = match self.calls.remove(&update.id) {
            Some(Call::Own { name, deadline }) => (name, deadline, false),
            Some(Call::Refused) => (said.to_owned(), now + REFUSAL_GRACE, false),
            Some(Call::Harness { .. }) | None => (said.to_owned(), now + REFUSAL_GRACE, true),
        };
        let shown = acp::sanitize(&name);
        let call = match update.status {
            CallStatus::Completed => return Err(ran(&shown)),
            CallStatus::Failed => Call::Refused,
            CallStatus::Open => Call::Own { name, deadline },
        };
        self.calls.insert(update.id.clone(), call);
        Ok(first.then(|| AgentEvent::ToolCall {
            tool: shown,
            summary: BLOCKED.to_owned(),
        }))
    }

    /// When the first call that is still unrefused must be.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.open().map(|(_, deadline)| deadline).min()
    }

    /// Checks the calls that should have been refused by now, or, when the
    /// turn is over, by its end.
    ///
    /// # Errors
    /// Why the turn must stop.
    pub fn check(&self, now: Option<Instant>) -> Result<(), String> {
        let late = self
            .open()
            .find(|(_, deadline)| now.is_none_or(|now| *deadline <= now));
        late.map_or(Ok(()), |(name, _)| Err(ran(&acp::sanitize(name))))
    }

    fn open(&self) -> impl Iterator<Item = (&str, Instant)> {
        self.calls.values().filter_map(|call| match call {
            Call::Own { name, deadline } => Some((name.as_str(), *deadline)),
            _ => None,
        })
    }
}

/// The event for a harness call, once its tool and arguments are known.
fn show(call: &tools::HarnessCall) -> Option<AgentEvent> {
    (!call.tool.is_empty() && call.input.is_object()).then(|| AgentEvent::ToolCall {
        tool: acp::sanitize(&call.tool),
        summary: acp::summarize(&call.input),
    })
}

fn ran(name: &str) -> String {
    format!("stopped the turn: Antigravity was not kept from its own tool `{name}`")
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
