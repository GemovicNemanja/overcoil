//! A service's readiness: what it writes to `OC_READY` once it serves, read at each check the
//! runtime makes until the service is ready, its process exits or its readiness timeout passes
//! (`spec/results/flows.md`, Readiness).
//!
//! The runtime reads the path with [`result::read_file`](crate::result::read_file), which opens
//! it without following a symbolic link and finds nothing unless a regular file is there, and
//! hands each check's bytes to a [`Readiness`]. Nothing here waits or reads a clock: when to
//! check and when to give up are the runtime's.

use serde_json::Value;

use overcoil_format::Severity;
use overcoil_format::v2::ValueSchema;

use crate::diagnostic::{ResultsDiagnostic, ResultsDiagnosticCode};
use crate::json::{self, Node};
use crate::redact::Redaction;
use crate::result::{MAX_RESULT_BYTES, MAX_RESULT_DEPTH};
use crate::values;

/// The readiness file's name inside the run directory, which `OC_READY` names.
pub const READY_FILE: &str = "ready.json";

/// What one check found at the readiness path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// A value that makes the service ready: the bytes follow the result file's Size, Encoding
    /// and Document rules, redaction changed nothing in them, and the value is valid against the
    /// service's `ready`.
    Ready(Value),
    /// Nothing at the path, or no regular file there.
    Nothing,
    /// A file that breaks one of those rules, which the service may still be writing, with the
    /// diagnostic it would leave if it were the last check.
    Broken(ResultsDiagnostic),
}

/// Judges the bytes one check found, or none, against the service's `ready`. Bytes that break a
/// Size or Encoding rule, or that are not RFC 8259 JSON, are `ready_invalid` with no field. Any
/// other value is redacted first: one that held a known value is `ready_redacted` at the first
/// string or member name redaction changed, whatever other rule it breaks. Otherwise one that
/// breaks a Document rule is `ready_invalid` with no field, and one that `ready` rejects is
/// `ready_invalid` at the first value that breaks it. Pointers are into the readiness value, and
/// none carries a known value.
pub fn check(found: Option<&[u8]>, redaction: &Redaction, ready: &ValueSchema) -> Check {
    let Some(bytes) = found else {
        return Check::Nothing;
    };
    let Some(node) = parse(bytes) else {
        return Check::Broken(broken(ResultsDiagnosticCode::ReadyInvalid, None));
    };
    let mut changed = None;
    let node = values::redact(node, redaction, "", &mut changed);
    if let Some(at) = changed {
        return Check::Broken(broken(ResultsDiagnosticCode::ReadyRedacted, Some(at)));
    }
    if !document(&node) {
        return Check::Broken(broken(ResultsDiagnosticCode::ReadyInvalid, None));
    }
    match values::first_invalid(ready, &node, "") {
        Some(at) => Check::Broken(broken(ResultsDiagnosticCode::ReadyInvalid, Some(at))),
        None => Check::Ready(json::to_value(&node)),
    }
}

/// The bytes as one JSON value under the result file's Size and Encoding rules and its JSON
/// rule, or none when they break one.
fn parse(bytes: &[u8]) -> Option<Node> {
    if bytes.len() > MAX_RESULT_BYTES || bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    json::parse(text, MAX_RESULT_DEPTH).ok()
}

/// Whether the value is a single object within the Document rules' depth and number bounds.
fn document(node: &Node) -> bool {
    let Node::Object(members) = node else {
        return false;
    };
    let mut numbers = Vec::new();
    for (name, value) in members {
        if json::too_deep(value) {
            return false;
        }
        json::unsupported_numbers(value, &json::child("", name), &mut numbers);
    }
    numbers.is_empty()
}

fn broken(code: ResultsDiagnosticCode, field: Option<String>) -> ResultsDiagnostic {
    ResultsDiagnostic {
        code,
        severity: Severity::Error,
        field,
        message: Some(code.message().to_owned()),
    }
}

/// One service's readiness across its checks. The first check that finds a valid value makes
/// the service ready with that value, and later checks change nothing. Until then, each check
/// replaces what the one before found, so a file the service was still writing is read again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Readiness {
    ready: Option<(Value, usize)>,
    last: Option<ResultsDiagnostic>,
    checks: usize,
}

impl Readiness {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one check, and returns the readiness value once the service is ready.
    pub fn observe(
        &mut self,
        found: Option<&[u8]>,
        redaction: &Redaction,
        ready: &ValueSchema,
    ) -> Option<&Value> {
        if self.ready.is_none() {
            match check(found, redaction, ready) {
                Check::Ready(value) => {
                    self.ready = Some((value, self.checks));
                    self.last = None;
                }
                Check::Nothing => self.last = None,
                Check::Broken(diagnostic) => self.last = Some(diagnostic),
            }
            self.checks += 1;
        }
        self.value()
    }

    /// The readiness value, once a check found one: what a `{service, ready}` binding reads.
    pub fn value(&self) -> Option<&Value> {
        self.ready.as_ref().map(|(value, _)| value)
    }

    /// The index of the check that found the readiness value, counting from 0.
    pub fn found_at(&self) -> Option<usize> {
        self.ready.as_ref().map(|(_, at)| *at)
    }

    /// The one diagnostic a service that never became ready carries: what the last check found
    /// when it found a file that broke a rule, and none when it found nothing or the service is
    /// ready.
    pub fn diagnostic(&self) -> Option<&ResultsDiagnostic> {
        self.last.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn port() -> ValueSchema {
        serde_json::from_value(json!({
            "type": "object",
            "required": ["port"],
            "properties": {"port": {"type": "integer", "minimum": 1024}}
        }))
        .unwrap()
    }

    fn code(check: &Check) -> Option<(&str, Option<&str>)> {
        match check {
            Check::Broken(diagnostic) => {
                Some((diagnostic.code.as_str(), diagnostic.field.as_deref()))
            }
            _ => None,
        }
    }

    #[test]
    fn the_document_rules_are_the_result_files() {
        let none = Redaction::none();
        for broken in [
            &b"\xEF\xBB\xBF{\"port\":5181}"[..],
            b"\xff",
            b"[5181]",
            b"{\"port\":5181.0}",
            b"{\"port\":5181,\"port\":5182}",
            b"",
        ] {
            assert_eq!(
                code(&check(Some(broken), &none, &port())),
                Some(("ready_invalid", None)),
                "{broken:?}"
            );
        }
        let deep = format!(
            "{{\"port\":5181,\"x\":{}{}}}",
            "[".repeat(64),
            "]".repeat(64)
        );
        assert_eq!(
            code(&check(Some(deep.as_bytes()), &none, &port())),
            Some(("ready_invalid", None))
        );
        let large = format!(
            "{{\"port\":5181,\"pad\":\"{}\"}}",
            "x".repeat(MAX_RESULT_BYTES)
        );
        assert_eq!(
            code(&check(Some(large.as_bytes()), &none, &port())),
            Some(("ready_invalid", None))
        );
    }

    #[test]
    fn a_ready_service_keeps_its_first_value() {
        let none = Redaction::none();
        let mut readiness = Readiness::new();
        assert_eq!(readiness.observe(None, &none, &port()), None);
        assert_eq!(
            readiness.observe(Some(b"{\"port\":5181}"), &none, &port()),
            Some(&json!({"port": 5181}))
        );
        assert_eq!(
            readiness.observe(Some(b"{\"port\":80}"), &none, &port()),
            Some(&json!({"port": 5181}))
        );
        assert_eq!(readiness.found_at(), Some(1));
        assert_eq!(readiness.diagnostic(), None);
    }

    #[test]
    fn the_last_check_decides_the_diagnostic() {
        let none = Redaction::none();
        let mut readiness = Readiness::new();
        readiness.observe(Some(b"{\"port\":80}"), &none, &port());
        assert_eq!(
            readiness.diagnostic().map(|d| d.field.as_deref()),
            Some(Some("/port"))
        );
        readiness.observe(None, &none, &port());
        assert_eq!(readiness.diagnostic(), None);
        assert_eq!(readiness.value(), None);
    }

    #[test]
    fn a_redacted_value_never_reaches_a_diagnostic() {
        let redaction = Redaction::new(["fake-secret-value"]);
        let found = check(
            Some(b"{\"port\":5181,\"fake-secret-value\":true}"),
            &redaction,
            &port(),
        );
        assert_eq!(code(&found), Some(("ready_redacted", Some("/[redacted]"))));
        assert!(!format!("{found:?}").contains("fake-secret-value"));
    }

    /// Redaction decides before the depth, number and single-object rules, so a value that held
    /// a known value is `ready_redacted` whatever else it breaks. Bytes that are not JSON can't
    /// be redacted and stay `ready_invalid` with no field.
    #[test]
    fn redaction_decides_before_the_document_rules() {
        let redaction = Redaction::new(["fake-secret-value"]);
        let deep = format!(
            "{{\"note\":\"fake-secret-value\",\"x\":{}{}}}",
            "[".repeat(64),
            "]".repeat(64)
        );
        for (bytes, at) in [
            (
                &b"{\"port\":5181.5,\"note\":\"fake-secret-value\"}"[..],
                "/note",
            ),
            (b"[\"fake-secret-value\"]", "/0"),
            (deep.as_bytes(), "/note"),
        ] {
            let found = check(Some(bytes), &redaction, &port());
            assert_eq!(
                code(&found),
                Some(("ready_redacted", Some(at))),
                "{bytes:?}"
            );
            assert!(!format!("{found:?}").contains("fake-secret-value"));
        }
        for bytes in [
            &b"{\"note\":\"fake-secret-value\""[..],
            b"\xEF\xBB\xBF{\"note\":\"fake-secret-value\"}",
        ] {
            assert_eq!(
                code(&check(Some(bytes), &redaction, &port())),
                Some(("ready_invalid", None)),
                "{bytes:?}"
            );
        }
        assert_eq!(
            code(&check(Some(b"{\"port\":5181.5}"), &redaction, &port())),
            Some(("ready_invalid", None))
        );
    }
}
