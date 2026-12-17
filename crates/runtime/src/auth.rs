//! Session proofs (`spec/protocol/principals.md`) and sensitive-value commitments
//! (`spec/policy/dispatch.md`): HMAC-SHA256 under a 32-byte key, compared in constant time.

pub use overcoil_store::crypto::{constant_time_eq, hmac_sha256};

use crate::base64;

/// The proof message: the label, the session ID, the principal ID and the raw challenge, each
/// followed by a zero byte except the last.
pub fn proof_message(session_id: &str, principal_id: &str, challenge: &[u8]) -> Vec<u8> {
    let mut message = Vec::new();
    message.extend_from_slice(b"overcoil-session-proof-1");
    message.push(0);
    message.extend_from_slice(session_id.as_bytes());
    message.push(0);
    message.extend_from_slice(principal_id.as_bytes());
    message.push(0);
    message.extend_from_slice(challenge);
    message
}

/// The proof a client sends, as base64url.
pub fn proof(key: &[u8; 32], session_id: &str, principal_id: &str, challenge: &[u8]) -> String {
    base64::encode_url(&hmac_sha256(
        key,
        &proof_message(session_id, principal_id, challenge),
    ))
}

/// Whether a proof verifies, compared in constant time. A proof that isn't base64url of the
/// right length never verifies.
pub fn verify_proof(
    key: &[u8; 32],
    session_id: &str,
    principal_id: &str,
    challenge: &[u8],
    proof: &str,
) -> bool {
    let Some(given) = base64::decode_url(proof) else {
        return false;
    };
    let expected = hmac_sha256(key, &proof_message(session_id, principal_id, challenge));
    constant_time_eq(&given, &expected)
}

/// A keyed commitment to a sensitive value, as base64url.
pub fn commitment(key: &[u8], command_id: &str, param: &str, value: &str) -> String {
    let mut message = Vec::new();
    message.extend_from_slice(b"overcoil-sensitive-commitment-1");
    message.push(0);
    message.extend_from_slice(command_id.as_bytes());
    message.push(0);
    message.extend_from_slice(param.as_bytes());
    message.push(0);
    message.extend_from_slice(value.as_bytes());
    base64::encode_url(&hmac_sha256(key, &message))
}
