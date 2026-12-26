//! What the daemon may say while the driver waits for Antigravity.

use std::io::Write;

use serde_json::Value;

use crate::protocol;
use crate::rpc::{self, DecodeError, Incoming, Line, Outbox, codes};

/// What a line from the daemon asks of the work that is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// Nothing; it was answered if it needed to be.
    None,
    /// Stop this turn.
    Cancel,
    /// Stop everything.
    Shutdown,
}

/// Reads a line that arrived while session `session_id`, if known yet, was
/// busy.
pub fn on_line<W: Write>(
    line: Result<Line, String>,
    session_id: Option<&str>,
    out: &mut Outbox<W>,
) -> Signal {
    let text = match line {
        Ok(Line::Text(text)) => text,
        Ok(Line::TooLarge) => return Signal::None,
        Ok(Line::Eof) | Err(_) => return Signal::Shutdown,
    };
    let (id, code, message) = match rpc::decode(&text) {
        Ok(Incoming::Notification { method, params }) => {
            return match method.as_str() {
                protocol::SHUTDOWN => Signal::Shutdown,
                protocol::CANCEL if targets(&params, session_id) => Signal::Cancel,
                _ => Signal::None,
            };
        }
        Ok(Incoming::Response { .. }) => return Signal::None,
        Ok(Incoming::Request { id, .. }) => (id, codes::BUSY, "the agent is busy".to_owned()),
        Err(DecodeError::Parse(msg)) => (Value::Null, codes::PARSE_ERROR, msg),
        Err(DecodeError::Invalid(msg)) => (Value::Null, codes::INVALID_REQUEST, msg),
    };
    let _ = out.respond_error(&id, code, &message);
    Signal::None
}

/// Whether a cancel names this session, or names none.
fn targets(params: &Value, session_id: Option<&str>) -> bool {
    let named = params["sessionId"].as_str();
    named.is_none() || session_id.is_none() || named == session_id
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(line: &str) -> Signal {
        let line = Ok(Line::Text(line.to_owned()));
        on_line(line, Some("s1"), &mut Outbox::new(Vec::new()))
    }

    #[test]
    fn only_a_cancel_of_this_session_cancels() {
        let cancel = |id: &str| {
            signal(&format!(
                r#"{{"method":"driver/cancel","params":{{"sessionId":"{id}"}}}}"#
            ))
        };
        assert_eq!(cancel("s1"), Signal::Cancel);
        assert_eq!(cancel("s2"), Signal::None);
        assert_eq!(signal(r#"{"method":"driver/cancel"}"#), Signal::Cancel);
        assert_eq!(signal(r#"{"method":"driver/shutdown"}"#), Signal::Shutdown);
    }

    #[test]
    fn a_closed_pipe_stops_everything_and_a_request_is_answered() {
        let mut out = Outbox::new(Vec::new());
        assert_eq!(on_line(Ok(Line::Eof), None, &mut out), Signal::Shutdown);
        let request = Ok(Line::Text(r#"{"id":7,"method":"driver/prompt"}"#.into()));
        assert_eq!(on_line(request, None, &mut out), Signal::None);
        let written = String::from_utf8(out.into_inner()).unwrap();
        assert!(written.contains(r#""code":-32001"#), "{written}");
    }
}
