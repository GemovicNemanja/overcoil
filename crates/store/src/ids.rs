//! Runtime-assigned identifiers: a prefix and 26 Crockford base32 characters
//! (`spec/protocol/envelopes.md`). The characters encode 48 bits of the instant and 80 further
//! bits, random for most identifiers, so an ID is never reused; clients read no meaning into it.

const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// Encodes an identifier from the instant and ten bytes.
pub fn encode(prefix: &str, time_ms: i64, random: &[u8; 10]) -> String {
    let time = u128::from(u64::try_from(time_ms).unwrap_or(0) & 0xffff_ffff_ffff);
    let mut value = time << 80;
    for (index, byte) in random.iter().enumerate() {
        value |= u128::from(*byte) << (72 - 8 * index);
    }
    let mut chars = [b'0'; 26];
    for slot in chars.iter_mut().rev() {
        *slot = ALPHABET[(value & 31) as usize];
        value >>= 5;
    }
    let mut id = String::with_capacity(prefix.len() + 26);
    id.push_str(prefix);
    id.push_str(std::str::from_utf8(&chars).unwrap_or("00000000000000000000000000"));
    id
}

/// Whether text is a Crockford base32 identifier with this prefix.
pub fn is_id(text: &str, prefix: &str) -> bool {
    text.strip_prefix(prefix)
        .is_some_and(|rest| rest.len() == 26 && rest.bytes().all(|b| ALPHABET.contains(&b)))
}
