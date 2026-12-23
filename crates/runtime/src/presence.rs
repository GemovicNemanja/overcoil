//! Human presence: which decisions need it, the decision fingerprint, and the checks the
//! runtime makes on an assertion before it appends the decision (`spec/policy/presence.md`).
//!
//! Everything here is a rule over values the caller supplies: the payload, the challenge the
//! store issued, the assertion the app sent and the instant it arrived. The runtime cannot
//! observe the authentication itself; the assertion's worth comes from the peer check on the
//! approval endpoint, and this module adds that the assertion covers this decision and no
//! other, once.

use std::sync::OnceLock;

use serde_json::Value;

use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceAssertion};
use overcoil_store::policy::{Payload, PayloadKind};

use crate::auth::constant_time_eq;
use crate::digests;

/// How long a challenge lives after it is issued: 120 seconds.
pub const CHALLENGE_LIFETIME_MS: i64 = 120_000;

const RECORDS_JSON: &str = include_str!("../../../spec/policy/records.json");

/// The presence requirement the registry states for a payload kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requirement {
    NotRequired,
    Required,
    /// Required when the named condition holds.
    Conditional,
}

fn registry() -> &'static Value {
    static REGISTRY: OnceLock<Value> = OnceLock::new();
    REGISTRY.get_or_init(|| serde_json::from_str(RECORDS_JSON).unwrap_or(Value::Null))
}

/// The registry's presence requirement for a kind. None when the embedded registry does not
/// name the kind, which the shapes tests catch.
pub fn requirement(kind: PayloadKind) -> Option<Requirement> {
    let kinds = registry().get("kinds")?.as_array()?;
    let entry = kinds
        .iter()
        .find(|entry| entry.get("kind").and_then(Value::as_str) == Some(kind.as_str()))?;
    match entry.get("presence").and_then(Value::as_str)? {
        "not_required" => Some(Requirement::NotRequired),
        "required" => Some(Requirement::Required),
        "conditional" => Some(Requirement::Conditional),
        _ => None,
    }
}

/// Whether a decision of this kind needs an assertion, given whether its condition holds.
/// A kind the registry lacks is treated as required, which fails closed.
pub fn requires_presence(kind: PayloadKind, condition_holds: bool) -> bool {
    match requirement(kind) {
        Some(Requirement::NotRequired) => false,
        Some(Requirement::Required) | None => true,
        Some(Requirement::Conditional) => condition_holds,
    }
}

/// The fingerprint of a decision that appends several records its first payload doesn't imply,
/// an admission that reconnects schedules (`spec/policy/presence.md`): the SHA-256 of the
/// canonical bytes of the array of payloads. One payload is [`decision_fingerprint`]'s.
pub fn decisions_fingerprint(payloads: &[Payload]) -> String {
    match payloads {
        [one] => decision_fingerprint(one),
        several => {
            let value = Value::Array(several.iter().map(presence_value).collect());
            digests::sha256_hex(value.to_string().as_bytes())
        }
    }
}

/// What of a payload a fingerprint covers ([`Payload::presence_value`]).
fn presence_value(payload: &Payload) -> Value {
    payload.presence_value().unwrap_or(Value::Null)
}

/// The decision fingerprint: the SHA-256 of the canonical bytes of the payload, or of the
/// `review` of an output folder's registration, as 64 lowercase hexadecimal digits. Members sorted by name, no whitespace, integers, and strings escaped as
/// `spec/format/digests.md` states, which for these documents is what `serde_json` writes.
pub fn decision_fingerprint(payload: &Payload) -> String {
    let value = presence_value(payload);
    digests::sha256_hex(value.to_string().as_bytes())
}

/// The fingerprint of a secret decision, which appends no record (`spec/policy/presence.md`):
/// the SHA-256 of the canonical bytes of the challenge's parameters, `{"secret_set": {"slot":
/// ...}}` or `{"secret_remove": {"slot": ...}}`. It binds the operation and the slot, and
/// nothing of a value.
pub fn secret_fingerprint(member: &str, slot: &str) -> String {
    let value = serde_json::json!({ member: { "slot": slot } });
    digests::sha256_hex(value.to_string().as_bytes())
}

/// The fingerprint of a secret import, which appends no record (`spec/policy/presence.md`): the
/// SHA-256 of the canonical bytes of the challenge's parameters, `{"secret_import":
/// {"decision": ..., "request_id": ...}}`. It binds the request, the file and every entry, and
/// nothing of a value.
pub fn import_fingerprint(
    challenge: &overcoil_protocol::decisions::SecretImportChallenge,
) -> String {
    let value = serde_json::json!({ "secret_import": challenge });
    digests::sha256_hex(&overcoil_format::canonical_json(&value))
}

/// The fingerprint of a typed value's save, which appends no record (`spec/policy/presence.md`):
/// the SHA-256 of the canonical bytes of the challenge's parameters, `{"secret_add":
/// {"decision": {"slot": ...}, "request_id": ...}}`. It binds the request and the slot, and
/// nothing of the value.
pub fn add_fingerprint(challenge: &overcoil_protocol::decisions::SecretAddChallenge) -> String {
    let value = serde_json::json!({ "secret_add": challenge });
    digests::sha256_hex(&overcoil_format::canonical_json(&value))
}

/// The decision fingerprint of a restore, which appends no record: the SHA-256 of the canonical
/// bytes of the challenge's parameters, `{"restore_command": {"command_id": ...}}`, so its
/// assertion binds the operation and the command (`spec/policy/presence.md`).
pub fn restore_fingerprint(command_id: &str) -> String {
    let value = serde_json::json!({ "restore_command": { "command_id": command_id } });
    digests::sha256_hex(value.to_string().as_bytes())
}

/// The fingerprint of a decision `presence.also_ask_for` adds presence to, whatever it appends
/// (`spec/policy/presence.md`, what the settings file changes): the SHA-256 of the canonical
/// bytes of the challenge's parameters, `{"<member>": ...}`. It binds the operation and what the
/// decision names, from which the runtime derives everything it writes; an offer's names no
/// sensitive input.
pub fn asked_fingerprint<T: serde::Serialize>(member: &str, decision: &T) -> String {
    let value = serde_json::json!({ member: decision });
    digests::sha256_hex(&overcoil_format::canonical_json(&value))
}

/// The challenge as the runtime issued it, in the form the check needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedChallenge {
    pub challenge: String,
    pub decision_fingerprint: String,
    pub expires_at_ms: i64,
    /// Whether a record already consumed it.
    pub used: bool,
}

/// Why an assertion is refused: the `reason` values of `presence_required` in
/// `spec/policy/errors.json`.
impl IssuedChallenge {
    /// The challenge as it binds a decision about the run `decided`, or about none: a challenge
    /// issued for another run, or for a run where the decision names none, or for none where it
    /// names one, binds no fingerprint the decision could carry, so its assertion is refused with
    /// `decision_mismatch` once every earlier check holds (`spec/policy/decisions.md`,
    /// `decision.confirm_run`).
    pub fn for_run(mut self, issued_for: Option<&str>, decided: Option<&str>) -> Self {
        if issued_for != decided {
            self.decision_fingerprint.clear();
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Missing,
    UnknownChallenge,
    Expired,
    Used,
    DecisionMismatch,
    /// The person used the account password while `presence.allow_password` in force doesn't
    /// let it stand in for Touch ID.
    PasswordNotAllowed,
    /// The assertion has the wrong shape: `invalid_params`, before any rule runs.
    Malformed,
}

impl Refusal {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::UnknownChallenge => "unknown_challenge",
            Self::Expired => "expired",
            Self::Used => "used",
            Self::DecisionMismatch => "decision_mismatch",
            Self::PasswordNotAllowed => "password_not_allowed",
            Self::Malformed => "malformed",
        }
    }
}

/// Judges an assertion against the challenge the store issued and the payload in the same
/// message. The runtime's implementation applies `presence.md`'s rules; a platform adapter may
/// stand in front of it with what the platform can add.
pub trait PresenceVerifier: Send + Sync {
    /// `issued` is the store's row for the assertion's challenge value, or none when the store
    /// never issued it. `now_ms` is when the decision arrived.
    fn verify(
        &self,
        issued: Option<&IssuedChallenge>,
        assertion: Option<&PresenceAssertion>,
        payload_fingerprint: &str,
        now_ms: i64,
    ) -> Result<(), Refusal>;
}

/// The rules of `spec/policy/presence.md`, and nothing else.
#[derive(Debug, Clone, Copy, Default)]
pub struct RuleVerifier;

fn is_challenge_value(text: &str) -> bool {
    text.len() == 43
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && text
            .as_bytes()
            .last()
            .is_some_and(|last| b"AEIMQUYcgkosw048".contains(last))
}

fn is_fingerprint(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn well_formed(assertion: &PresenceAssertion) -> bool {
    assertion.presence_assertion == PRESENCE_ASSERTION_VERSION
        && is_challenge_value(&assertion.challenge)
        && is_fingerprint(&assertion.decision_fingerprint)
        && overcoil_store::instant::parse_time(&assertion.authenticated_at).is_some()
}

impl PresenceVerifier for RuleVerifier {
    fn verify(
        &self,
        issued: Option<&IssuedChallenge>,
        assertion: Option<&PresenceAssertion>,
        payload_fingerprint: &str,
        now_ms: i64,
    ) -> Result<(), Refusal> {
        let Some(assertion) = assertion else {
            return Err(Refusal::Missing);
        };
        if !well_formed(assertion) {
            return Err(Refusal::Malformed);
        }
        let Some(issued) = issued else {
            return Err(Refusal::UnknownChallenge);
        };
        if !constant_time_eq(issued.challenge.as_bytes(), assertion.challenge.as_bytes()) {
            return Err(Refusal::UnknownChallenge);
        }
        if issued.used {
            return Err(Refusal::Used);
        }
        if now_ms > issued.expires_at_ms {
            return Err(Refusal::Expired);
        }
        if assertion.decision_fingerprint != issued.decision_fingerprint
            || assertion.decision_fingerprint != payload_fingerprint
        {
            return Err(Refusal::DecisionMismatch);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_names_every_kind() {
        for kind in PayloadKind::ALL.iter().copied() {
            assert!(requirement(kind).is_some(), "{}", kind.as_str());
        }
        assert_eq!(
            requirement(PayloadKind::ClientEnrollment),
            Some(Requirement::Required)
        );
        assert_eq!(
            requirement(PayloadKind::Revocation),
            Some(Requirement::NotRequired)
        );
        // Every approval is one tap, and so is changing how long history is kept.
        assert!(requires_presence(PayloadKind::Admission, false));
        assert!(requires_presence(PayloadKind::RetentionSettings, false));
        assert!(requires_presence(PayloadKind::ProfileDefinition, true));
        assert!(!requires_presence(PayloadKind::ProfileDefinition, false));
    }

    #[test]
    fn challenge_values_have_the_schema_shape() {
        assert!(is_challenge_value(
            "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY"
        ));
        assert!(!is_challenge_value(
            "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWZ"
        ));
        assert!(!is_challenge_value("short"));
        assert!(is_fingerprint(&"0".repeat(64)));
        assert!(!is_fingerprint(&"0".repeat(63)));
        assert!(!is_fingerprint(&"G".repeat(64)));
    }
}
