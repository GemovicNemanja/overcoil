//! Runtime-assigned identifiers: a prefix and 26 Crockford base32 characters
//! (`spec/protocol/envelopes.md`), encoded by the store, which derives some itself, and command
//! IDs.

pub use overcoil_store::ids::{encode, is_id};

/// A command ID from sixteen random bytes: a lowercase version 4 UUID (`ARCHITECTURE.md` §3.1). The
/// runtime generates one when it creates or adopts a command.
pub fn command_id(random: &[u8; 16]) -> String {
    let mut bytes = *random;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_have_the_documented_shape() {
        let id = encode("run_", 1_772_442_240_000, &[0xff; 10]);
        assert_eq!(id.len(), 30);
        assert!(is_id(&id, "run_"));
        assert!(!is_id(&id, "ses_"));
        assert!(id.ends_with("zzzzzzzzzzzzzzzz"));
        assert_eq!(encode("x_", 0, &[0; 10]), format!("x_{}", "0".repeat(26)));
        assert!(!is_id("run_0123456789abcdefghijklmnop", "run_"));
    }

    #[test]
    fn command_ids_are_lowercase_version_4_uuids() {
        let id = command_id(&[0xff; 16]);
        assert_eq!(id, "ffffffff-ffff-4fff-bfff-ffffffffffff");
        assert_eq!(command_id(&[0; 16]), "00000000-0000-4000-8000-000000000000");
        assert!(overcoil_catalogue::is_command_id(&id));
    }
}
