//! Base64 in the two alphabets the protocol uses: URL-safe without padding for keys, challenges
//! and proofs (RFC 4648 section 5), and the standard alphabet with padding for output chunks
//! that aren't UTF-8.

const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// URL-safe alphabet, no padding.
pub fn encode_url(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk.first().copied().unwrap_or(0);
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let bits = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        let sextets = [bits >> 18, (bits >> 12) & 63, (bits >> 6) & 63, bits & 63];
        for sextet in sextets.iter().take(chunk.len() + 1) {
            out.push(char::from(
                URL.get(*sextet as usize).copied().unwrap_or(b'A'),
            ));
        }
    }
    out
}

fn decode(alphabet: &[u8; 64], text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut bits = 0u32;
    let mut count = 0u32;
    for byte in text.bytes() {
        let value = alphabet.iter().position(|c| *c == byte)? as u32;
        bits = (bits << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(((bits >> count) & 0xff) as u8);
        }
    }
    // The leftover bits of a well-formed encoding are zero.
    if bits & ((1u32 << count) - 1) != 0 {
        return None;
    }
    Some(out)
}

/// Decodes the URL-safe alphabet without padding. Refuses padding, other characters and a length
/// no byte sequence encodes to.
pub fn decode_url(text: &str) -> Option<Vec<u8>> {
    decode(URL, text)
}

/// Decodes the standard alphabet with padding, as output chunks carry it.
pub fn decode_standard(text: &str) -> Option<Vec<u8>> {
    let trimmed = text.trim_end_matches('=');
    if !text.len().is_multiple_of(4) || text.len() - trimmed.len() > 2 {
        return None;
    }
    decode(STANDARD, trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_encoding_round_trips() {
        let key: Vec<u8> = (0u8..32).collect();
        let encoded = encode_url(&key);
        assert_eq!(encoded, "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8");
        assert_eq!(decode_url(&encoded).unwrap(), key);
        assert_eq!(decode_url("").unwrap(), Vec::<u8>::new());
        assert_eq!(decode_url("AA=="), None);
        assert_eq!(decode_url("A"), None);
        assert_eq!(decode_url("AB"), None, "non-zero leftover bits");
        assert_eq!(decode_url("-_8"), Some(vec![0xfb, 0xff]));
    }

    #[test]
    fn standard_decoding_takes_padding() {
        assert_eq!(decode_standard(""), Some(vec![]));
        assert_eq!(decode_standard("Zg=="), Some(b"f".to_vec()));
        assert_eq!(decode_standard("Zm8="), Some(b"fo".to_vec()));
        assert_eq!(decode_standard("Zm9v"), Some(b"foo".to_vec()));
        assert_eq!(decode_standard("+/8="), Some(vec![0xfb, 0xff]));
        assert_eq!(decode_standard("Zg="), None);
        assert_eq!(decode_standard("Zg"), None);
        assert_eq!(decode_standard("Z==="), None);
    }
}
