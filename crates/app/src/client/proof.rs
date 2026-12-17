//! The session proof of `spec/protocol/principals.md`: HMAC-SHA256 under the credential's key
//! over the label, the session ID, the principal ID and the raw challenge.

use sha2::{Digest, Sha256};

use super::base64;

const BLOCK: usize = 64;
const LABEL: &[u8] = b"overcoil-session-proof-1";

/// HMAC-SHA256 (RFC 2104) of a message under a key of any length.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut padded = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = Sha256::digest(key);
        padded[..32].copy_from_slice(&digest);
    } else {
        padded[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(padded.map(|b| b ^ 0x36));
    inner.update(message);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(padded.map(|b| b ^ 0x5c));
    outer.update(inner);
    outer.finalize().into()
}

/// The proof message: the label, the session ID, the principal ID and the raw challenge, each
/// followed by a zero byte except the last.
pub fn message(session_id: &str, principal_id: &str, challenge: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(
        LABEL.len() + session_id.len() + principal_id.len() + challenge.len() + 3,
    );
    message.extend_from_slice(LABEL);
    message.push(0);
    message.extend_from_slice(session_id.as_bytes());
    message.push(0);
    message.extend_from_slice(principal_id.as_bytes());
    message.push(0);
    message.extend_from_slice(challenge);
    message
}

/// The proof the client sends, as base64url.
pub fn proof(key: &[u8], session_id: &str, principal_id: &str, challenge: &[u8]) -> String {
    base64::encode_url(&hmac_sha256(
        key,
        &message(session_id, principal_id, challenge),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_a_known_vector() {
        // RFC 4231 test case 2.
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
