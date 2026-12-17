//! Error objects built from the registries, `spec/protocol/errors.json` and the `policy`
//! area's `spec/policy/errors.json` for the codes only the approval endpoint returns, which the
//! crate embeds at compile time so every code it returns carries the registry's retry class and
//! next step.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde_json::{Map, Value};

use overcoil_protocol::envelope::{NextStep, ProtocolError};
use overcoil_protocol::errors::{AreaErrorRegistry, ErrorRegistry};

const REGISTRY_JSON: &str = include_str!("../../../spec/protocol/errors.json");
const POLICY_REGISTRY_JSON: &str = include_str!("../../../spec/policy/errors.json");
const SCHEDULING_REGISTRY_JSON: &str = include_str!("../../../spec/scheduling/errors.json");

/// The registry as data, parsed once.
pub struct Registry {
    registry: ErrorRegistry,
    actions: BTreeMap<String, String>,
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        // The embedded file is the contract's own registry, checked into the repository; a
        // registry that doesn't parse is a build defect, and every error would then carry
        // no retry class, which the tests catch.
        let mut registry: ErrorRegistry =
            serde_json::from_str(REGISTRY_JSON).unwrap_or(ErrorRegistry {
                protocol: 0,
                overcoil_cli: 0,
                exit_codes: Vec::new(),
                next_step_actions: Vec::new(),
                codes: Vec::new(),
            });
        for area in [POLICY_REGISTRY_JSON, SCHEDULING_REGISTRY_JSON] {
            if let Ok(area) = serde_json::from_str::<AreaErrorRegistry>(area) {
                registry.codes.extend(area.codes);
            }
        }
        let actions = registry
            .next_step_actions
            .iter()
            .map(|action| (action.action.clone(), action.meaning.clone()))
            .collect();
        Registry { registry, actions }
    })
}

/// Whether the registry knows the code.
pub fn is_registered(code: &str) -> bool {
    registry().registry.codes.iter().any(|c| c.code == code)
}

/// The exit code the registry gives a code, for the process that reports it.
pub fn exit_code(code: &str) -> Option<i32> {
    registry()
        .registry
        .codes
        .iter()
        .find(|c| c.code == code)
        .and_then(|c| c.exit)
}

/// Whether the registry says a refusal with this code records the request ID.
pub fn consumes_request_id(code: &str) -> bool {
    registry()
        .registry
        .codes
        .iter()
        .any(|c| c.code == code && c.consumes_request_id)
}

/// Builds the error object for a registered code. `field` is a JSON Pointer into the request,
/// and `details` follows the code's details schema. The object is boxed because it is large and
/// travels through many `Result`s.
pub fn error(
    code: &str,
    message: impl Into<String>,
    field: Option<&str>,
    details: Value,
) -> Box<ProtocolError> {
    let registry = registry();
    let entry = registry.registry.codes.iter().find(|c| c.code == code);
    let (retryable, action) = entry
        .map(|entry| (entry.retryable, entry.next_step.as_str()))
        .unwrap_or((false, "none"));
    let next_step = (action != "none").then(|| NextStep {
        action: action.to_owned(),
        text: registry
            .actions
            .get(action)
            .cloned()
            .unwrap_or_else(|| action.to_owned()),
        command: None,
    });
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
        next_step,
        details,
    })
}

/// The next step of an action, with the registry's text for it and no command.
pub fn action_step(action: &str) -> NextStep {
    NextStep {
        action: action.to_owned(),
        text: registry()
            .actions
            .get(action)
            .cloned()
            .unwrap_or_else(|| action.to_owned()),
        command: None,
    }
}

/// The registry's usual next step for a code, `none` included, or none for a code the registry
/// doesn't know.
pub fn usual_next_step(code: &str) -> Option<NextStep> {
    registry()
        .registry
        .codes
        .iter()
        .find(|c| c.code == code)
        .map(|entry| action_step(&entry.next_step))
}

/// An error with no details and no field.
pub fn simple(code: &str, message: impl Into<String>) -> Box<ProtocolError> {
    error(code, message, None, Value::Object(Map::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_carry_the_registry_values() {
        let retry = simple("runtime_starting", "Starting.");
        assert!(retry.retryable);
        assert_eq!(retry.next_step.as_ref().unwrap().action, "retry_later");
        let none = simple("invalid_frame", "Bad frame.");
        assert!(!none.retryable);
        assert!(none.next_step.is_none());
        assert!(consumes_request_id("not_approved"));
        assert!(!consumes_request_id("invalid_input"));
        assert!(is_registered("run_not_found"));
        assert!(is_registered("presence_required"));
        assert_eq!(exit_code("presence_required"), None);
        assert!(!is_registered("made_up"));
    }
}
