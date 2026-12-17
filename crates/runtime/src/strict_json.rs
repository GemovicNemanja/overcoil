//! The JSON rules of `spec/protocol/transport.md` that a lenient parser doesn't enforce: no
//! duplicate member names at any depth, no fractional numbers, and every integer within
//! plus or minus 2^53 - 1. Lone surrogates are already refused by the parser.

use std::collections::HashSet;
use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

use overcoil_protocol::frame::{FrameError, payload_object};

const MAX_INTEGER: u64 = 9_007_199_254_740_991;

/// A value that deserializes only when every JSON rule holds.
struct Strict;

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictVisitor)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Strict;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value within the protocol\u{2019}s rules")
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Strict, E> {
        Ok(Strict)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Strict, E> {
        Ok(Strict)
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<Strict, E> {
        Ok(Strict)
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Strict, E> {
        if value.unsigned_abs() > MAX_INTEGER {
            return Err(E::custom("integer beyond 2^53-1"));
        }
        Ok(Strict)
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Strict, E> {
        if value > MAX_INTEGER {
            return Err(E::custom("integer beyond 2^53-1"));
        }
        Ok(Strict)
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Strict, E> {
        Err(E::custom("fractional number"))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Strict, A::Error> {
        while seq.next_element::<Strict>()?.is_some() {}
        Ok(Strict)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Strict, A::Error> {
        let mut seen = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key) {
                return Err(de::Error::custom("duplicate member"));
            }
            map.next_value::<Strict>()?;
        }
        Ok(Strict)
    }
}

/// Checks a frame payload against every framing rule and returns its object. Any failure is
/// `invalid_frame`.
pub fn strict_object(payload: &[u8]) -> Result<Map<String, Value>, FrameError> {
    let object = payload_object(payload)?;
    let text = std::str::from_utf8(payload).map_err(|_| FrameError::PayloadNotUtf8)?;
    serde_json::from_str::<Strict>(text).map_err(|_| FrameError::PayloadNotObject)?;
    Ok(object)
}

/// Splits a byte stream into its frames' objects, as the session reader does: the length prefix
/// decides before the payload is read, and each payload must pass every rule.
pub fn frames(mut bytes: &[u8]) -> Result<Vec<Map<String, Value>>, FrameError> {
    let mut objects = Vec::new();
    while !bytes.is_empty() {
        match overcoil_protocol::frame::decode(bytes)? {
            Some(frame) => {
                objects.push(strict_object(frame.payload)?);
                bytes = &bytes[frame.consumed..];
            }
            None => return Err(FrameError::PayloadNotObject),
        }
    }
    Ok(objects)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_what_the_rules_forbid_and_accepts_the_rest() {
        assert!(
            strict_object(br#"{"a": 1, "b": [true, null, "x", {"c": -9007199254740991}]}"#).is_ok()
        );
        assert!(strict_object(br#"{"a": 1, "a": 2}"#).is_err());
        assert!(strict_object(br#"{"a": {"b": 1, "b": 2}}"#).is_err());
        assert!(strict_object(br#"{"a": 1.5}"#).is_err());
        assert!(strict_object(br#"{"a": 1e2}"#).is_err());
        assert!(strict_object(br#"{"a": 9007199254740992}"#).is_err());
        assert!(strict_object(br#"{"a": -9007199254740992}"#).is_err());
        assert!(strict_object(br#"{"a": "\ud800"}"#).is_err());
    }
}
