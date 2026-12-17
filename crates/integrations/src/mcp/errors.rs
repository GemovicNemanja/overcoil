//! The errors the adapter raises itself (`spec/mcp/errors.md`), each with the retry class and
//! next-step action `spec/protocol/errors.json` gives its code, and a null `next_step.command`,
//! since an agent here has no command line to run.

use std::sync::OnceLock;

use serde_json::{Map, Value, json};

use overcoil_protocol::envelope::{NextStep, ProtocolError};
use overcoil_protocol::errors::ErrorRegistry;

const REGISTRY_JSON: &str = include_str!("../../../../spec/protocol/errors.json");

fn registry() -> Option<&'static ErrorRegistry> {
    static REGISTRY: OnceLock<Option<ErrorRegistry>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| serde_json::from_str(REGISTRY_JSON).ok())
        .as_ref()
}

/// What the agent is asked to do for each next-step action the adapter's own errors carry. The
/// registry's meanings address the person; these address the agent in front of them.
fn next_step_text(action: &str) -> &'static str {
    match action {
        "open_app" => "Ask the person to open Overcoil.",
        "run_doctor" => "Ask the person to run Overcoil's diagnostics.",
        "fix_request" => "Correct the arguments and call again.",
        _ => "Tell the person what happened.",
    }
}

/// The `details.reason` values of `runtime_unavailable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreachable {
    SocketPathTooLong,
    SocketMissing,
    SocketUntrusted,
    ConnectionRefused,
    HandshakeTimeout,
    ConnectionClosed,
}

impl Unreachable {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SocketPathTooLong => "socket_path_too_long",
            Self::SocketMissing => "socket_missing",
            Self::SocketUntrusted => "socket_untrusted",
            Self::ConnectionRefused => "connection_refused",
            Self::HandshakeTimeout => "handshake_timeout",
            Self::ConnectionClosed => "connection_closed",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::SocketMissing | Self::ConnectionRefused => "The Overcoil runtime is not running.",
            Self::SocketPathTooLong | Self::SocketUntrusted => {
                "The Overcoil runtime's endpoint can't be trusted or reached."
            }
            Self::HandshakeTimeout => "The Overcoil runtime did not answer in time.",
            Self::ConnectionClosed => "The connection to the Overcoil runtime ended.",
        }
    }
}

fn error(code: &str, message: &str, details: Value) -> ProtocolError {
    let entry = registry().and_then(|registry| registry.codes.iter().find(|e| e.code == code));
    let retryable = entry.is_some_and(|entry| entry.retryable);
    let next_step = entry
        .map(|entry| entry.next_step.as_str())
        .filter(|action| *action != "none")
        .map(|action| NextStep {
            action: action.to_owned(),
            text: next_step_text(action).to_owned(),
            command: None,
        });
    ProtocolError {
        code: code.to_owned(),
        message: message.to_owned(),
        field: None,
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable,
        next_step,
        details: match details {
            Value::Object(map) => map,
            _ => Map::new(),
        },
    }
}

/// `runtime_unavailable` with its reason.
pub fn runtime_unavailable(reason: Unreachable) -> ProtocolError {
    error(
        "runtime_unavailable",
        reason.message(),
        json!({"reason": reason.as_str()}),
    )
}

/// `invalid_params` for a `guidance_get` that names sections the registry doesn't hold.
pub fn unknown_sections(unknown: &[String]) -> ProtocolError {
    let mut refused = error(
        "invalid_params",
        &format!(
            "The guidance has no section named {}. Call guidance_get without sections to list them.",
            unknown.join(", ")
        ),
        json!({"unknown_sections": unknown}),
    );
    refused.field = Some("/params/sections".to_owned());
    refused
}

/// `internal_error`: a defect in the adapter, named by `incident`.
pub fn internal_error(incident: &str, message: &str) -> ProtocolError {
    error("internal_error", message, json!({"incident": incident}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_adapter_errors_carry_the_registry_values_and_no_command_line() {
        let unavailable = runtime_unavailable(Unreachable::SocketMissing);
        assert!(unavailable.retryable);
        let step = unavailable.next_step.unwrap();
        assert_eq!(step.action, "open_app");
        assert_eq!(step.command, None);
        let internal = internal_error("protocol", "The runtime sent something unreadable.");
        assert!(!internal.retryable);
        assert_eq!(internal.next_step.unwrap().action, "run_doctor");
        assert_eq!(internal.details["incident"], "protocol");
    }
}
