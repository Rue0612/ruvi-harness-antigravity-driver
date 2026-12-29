//! The models of the signed-in account, as `agy models` lists them.
//!
//! Only an account has a list, so there is none without a lent login. Each id
//! is already the exact model, version included: the driver has no table of
//! its own.

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::inbox::{self, Input};
use crate::options::Options;
use crate::rpc::Line;
use crate::{acp, agent, agy_cmd, sign_in};

/// How long the list may take: it comes over the network.
const TIMEOUT: Duration = Duration::from_secs(15);
/// The most models taken.
const MAX_MODELS: usize = 100;
/// The longest id taken.
const MAX_ID_BYTES: usize = 128;

/// The models, or none when nobody is signed in.
///
/// # Errors
/// There is a login, and Antigravity didn't list its models.
pub fn list(options: &Options) -> Result<Vec<Value>, String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    if !sign_in::is_lent(Path::new(&home)) {
        return Ok(Vec::new());
    }
    let cwd = agent::prepare()?;
    let mut child = agy_cmd::models(options, &cwd)
        .spawn()
        .map_err(|err| agent::could_not_start(options, &err))?;
    let (tx, rx) = mpsc::sync_channel(inbox::MAX_PENDING_RPC_FRAMES);
    if let Some(stdout) = child.stdout.take() {
        inbox::spawn_agent_reader(stdout, tx, 0);
    }
    let deadline = Instant::now() + TIMEOUT;
    let mut models = Vec::new();
    let whole = loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Input::Agent {
                line: Line::Text(text),
                ..
            }) => {
                if models.len() < MAX_MODELS {
                    models.extend(model(&text));
                }
            }
            Ok(Input::Agent {
                line: Line::Eof, ..
            }) => break true,
            Ok(_) => {}
            Err(_) => break false,
        }
    };
    if !whole {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|err| err.to_string())?;
    if whole && status.success() {
        Ok(models)
    } else {
        Err("Antigravity didn't list its models".into())
    }
}

/// One line, `id<TAB>label`. The id ends up in a command line.
fn model(line: &str) -> Option<Value> {
    let (id, label) = line.split_once('\t')?;
    let named = !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b));
    named.then(|| json!({ "id": id, "label": acp::sanitize(label.trim()) }))
}
