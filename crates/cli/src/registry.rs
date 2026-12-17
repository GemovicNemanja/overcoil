//! The error registry, `spec/protocol/errors.json`, embedded at compile time so every error the
//! CLI reports carries the registry's retry class, next step and exit code.

use std::sync::OnceLock;

use serde_json::{Map, Value};

use overcoil_protocol::envelope::{NextStep, ProtocolError};
use overcoil_protocol::errors::{ErrorRegistry, ExitCode};

const REGISTRY_JSON: &str = include_str!("../../../spec/protocol/errors.json");

fn registry() -> &'static ErrorRegistry {
    static REGISTRY: OnceLock<ErrorRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        // The embedded file is the contract's own registry, checked into the repository. A
        // registry that doesn't parse is a build defect, and every code would then map to the
        // internal-error exit, which the exit-code tests catch.
        serde_json::from_str(REGISTRY_JSON).unwrap_or(ErrorRegistry {
            protocol: 0,
            overcoil_cli: 0,
            exit_codes: Vec::new(),
            next_step_actions: Vec::new(),
            codes: Vec::new(),
        })
    })
}

/// The frozen exit code table.
pub fn exit_codes() -> &'static [ExitCode] {
    &registry().exit_codes
}

/// The exit a registered error code maps to.
pub fn exit_code(code: &str) -> Option<i32> {
    registry()
        .codes
        .iter()
        .find(|entry| entry.code == code)
        .and_then(|entry| entry.exit)
}

/// The exit code the table names, such as `internal_error` or `ok`.
pub fn exit_named(name: &str) -> Option<i32> {
    registry()
        .exit_codes
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.exit)
}

/// The next step for a registered action, or none for `none` and for an unknown action.
pub fn next_step(action: &str) -> Option<NextStep> {
    if action == "none" {
        return None;
    }
    registry()
        .next_step_actions
        .iter()
        .find(|entry| entry.action == action)
        .map(|entry| NextStep {
            action: entry.action.clone(),
            text: entry.meaning.clone(),
            command: None,
        })
}

/// Builds the error object for a registered code. `field` is a JSON Pointer into the request and
/// `details` follows the code's details schema. The object is boxed because it is large.
pub fn error(
    code: &str,
    message: impl Into<String>,
    field: Option<&str>,
    details: Value,
) -> Box<ProtocolError> {
    let entry = registry().codes.iter().find(|entry| entry.code == code);
    let (retryable, action) = entry
        .map(|entry| (entry.retryable, entry.next_step.as_str()))
        .unwrap_or((false, "none"));
    let details = match details {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    Box::new(ProtocolError {
        code: code.to_owned(),
        message: message.into(),
        field: field.map(str::to_owned),
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable,
        next_step: next_step(action),
        details,
    })
}

/// An error with no field and no details.
pub fn simple(code: &str, message: impl Into<String>) -> Box<ProtocolError> {
    error(code, message, None, Value::Object(Map::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_carry_the_registry_values() {
        let unavailable = simple("runtime_unavailable", "Not running.");
        assert!(unavailable.retryable);
        assert_eq!(unavailable.next_step.as_ref().unwrap().action, "open_app");
        assert_eq!(exit_code("runtime_unavailable"), Some(8));
        let interrupted = simple("interrupted", "Stopped.");
        assert!(interrupted.next_step.is_none());
        assert_eq!(exit_code("interrupted"), Some(130));
        assert_eq!(exit_named("internal_error"), Some(1));
        assert_eq!(exit_code("made_up"), None);
        assert!(next_step("wait_for_person").is_some());
        assert!(next_step("none").is_none());
    }
}
