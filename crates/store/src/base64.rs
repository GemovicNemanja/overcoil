//! Base64 in the two alphabets the protocol uses: URL-safe without padding for keys, challenges
//! and proofs (RFC 4648 section 5), and the standard alphabet with padding for output chunks.

const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode(alphabet: &[u8; 64], bytes: &[u8], pad: bool) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let bits = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        let sextets = [bits >> 18, (bits >> 12) & 63, (bits >> 6) & 63, bits & 63];
        let emitted = chunk.len() + 1;
        for (index, sextet) in sextets.iter().enumerate() {
            if index < emitted {
                out.push(char::from(alphabet[*sextet as usize]));
            } else if pad {
                out.push('=');
            }
        }
    }
    out
}

/// URL-safe alphabet, no padding: keys, challenges, proofs and commitments.
pub fn encode_url(bytes: &[u8]) -> String {
    encode(URL, bytes, false)
}

/// Standard alphabet with padding: output chunks that aren't UTF-8.
pub fn encode_standard(bytes: &[u8]) -> String {
    encode(STANDARD, bytes, true)
}

/// Decodes the URL-safe alphabet without padding. Refuses padding, other characters and a length
/// no byte sequence encodes to.
pub fn decode_url(text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut bits = 0u32;
    let mut count = 0u32;
    for byte in text.bytes() {
        let value = URL.iter().position(|c| *c == byte)? as u32;
        bits = (bits << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(((bits >> count) & 0xff) as u8);
        }
    }
    // The leftover bits of a well-formed encoding are zero.
    if bits & ((1 << count) - 1) != 0 {
        return None;
    }
    Some(out)
}

/// Decodes the standard alphabet with padding, as [`encode_standard`] writes it. Refuses a
/// length that isn't a multiple of four, padding anywhere but the end, and the URL-safe
/// characters.
pub fn decode_standard(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let body = text
        .strip_suffix("==")
        .or_else(|| text.strip_suffix('='))
        .unwrap_or(text);
    if body.contains(['=', '-', '_']) {
        return None;
    }
    decode_url(&body.replace('+', "-").replace('/', "_"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_encoding_round_trips_and_refuses_what_it_never_writes() {
        for bytes in [
            &b""[..],
            b"f",
            b"fo",
            b"foo",
            b"# Error report\n",
            &[0xfb, 0xff, 0xfe],
        ] {
            assert_eq!(decode_standard(&encode_standard(bytes)).unwrap(), bytes);
        }
        assert_eq!(encode_standard(&[0xfb, 0xff, 0xfe]), "+//+");
        for refused in ["Zg", "Zg=", "Z=g=", "-_-_", "Zm9v===="] {
            assert_eq!(decode_standard(refused), None, "{refused}");
        }
    }

    #[test]
    fn url_encoding_round_trips_and_matches_the_fixtures_alphabet() {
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
    fn standard_encoding_pads() {
        assert_eq!(encode_standard(b""), "");
        assert_eq!(encode_standard(b"f"), "Zg==");
        assert_eq!(encode_standard(b"fo"), "Zm8=");
        assert_eq!(encode_standard(b"foo"), "Zm9v");
        assert_eq!(encode_standard(&[0xfb, 0xff]), "+/8=");
    }
}
