//! Method names and constants of the `ruvi-harness-driver` v1 protocol, as
//! defined by `ruvi-harnessd` (`backend::driver`).
//!
//! `driver/request_permission` is missing on purpose: this driver refuses
//! Antigravity's own tools itself, and the harness asks about its own.

/// Protocol version this driver speaks.
pub const PROTOCOL_VERSION: u64 = 1;

/// Initialize the driver; returns capabilities and the model catalog.
pub const INITIALIZE: &str = "driver/initialize";
/// Open or resume a session.
pub const SESSION_OPEN: &str = "driver/session_open";
/// Run one prompt turn, streaming [`EVENT`] notifications.
pub const PROMPT: &str = "driver/prompt";
/// Fork a session (not supported by this driver).
pub const FORK: &str = "driver/fork";
/// Notification: cancel the running turn.
pub const CANCEL: &str = "driver/cancel";
/// Notification: stop the driver.
pub const SHUTDOWN: &str = "driver/shutdown";
/// Notification from the driver: one streamed event.
pub const EVENT: &str = "driver/event";
