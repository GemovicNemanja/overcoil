//! Framing: `spec/protocol/transport.md`.
//!
//! A frame is a 4-byte unsigned big-endian length followed by that many payload bytes. This module
//! only moves bytes: it never reads a socket, and it never decides what a payload means beyond the
//! framing rules it states.

use std::fmt;

/// The largest payload a frame may carry, in bytes: 8 MiB.
pub const MAX_FRAME_BYTES: u32 = 8 * 1024 * 1024;

/// The length prefix's size.
pub const LENGTH_PREFIX_BYTES: usize = 4;

/// Why bytes aren't a frame. Every variant is reported as `invalid_frame`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// The length prefix is 0 or above [`MAX_FRAME_BYTES`]. The payload is never read.
    LengthOutOfBounds { length: u32 },
    /// The payload isn't UTF-8.
    PayloadNotUtf8,
    /// The payload isn't one JSON object with nothing but whitespace around it.
    PayloadNotObject,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LengthOutOfBounds { length } => {
                write!(f, "frame length {length} is outside 1 to {MAX_FRAME_BYTES}")
            }
            Self::PayloadNotUtf8 => f.write_str("frame payload isn\u{2019}t UTF-8"),
            Self::PayloadNotObject => {
                f.write_str("frame payload isn\u{2019}t a single JSON object")
            }
        }
    }
}

impl std::error::Error for FrameError {}

/// A decoded frame: its payload and how many input bytes it took, prefix included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    pub payload: &'a [u8],
    pub consumed: usize,
}

/// Wraps a payload in a frame. Fails when the payload's length is out of bounds.
pub fn encode(payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    let length = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(FrameError::LengthOutOfBounds { length });
    }
    let mut frame = Vec::with_capacity(LENGTH_PREFIX_BYTES + payload.len());
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

/// Reads the frame at the start of `bytes`.
///
/// Returns `Ok(None)` when the bytes hold a partial frame and more input is needed, and reports a
/// length out of bounds from the prefix alone, without touching the payload.
pub fn decode(bytes: &[u8]) -> Result<Option<Frame<'_>>, FrameError> {
    let Some(prefix) = bytes.get(..LENGTH_PREFIX_BYTES) else {
        return Ok(None);
    };
    let length = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(FrameError::LengthOutOfBounds { length });
    }
    let end = LENGTH_PREFIX_BYTES + length as usize;
    match bytes.get(LENGTH_PREFIX_BYTES..end) {
        Some(payload) => Ok(Some(Frame {
            payload,
            consumed: end,
        })),
        None => Ok(None),
    }
}

/// Checks a payload against the framing's JSON rules that need no schema: UTF-8 without a
/// byte-order mark, and exactly one JSON object with only whitespace around it. Returns the object.
pub fn payload_object(
    payload: &[u8],
) -> Result<serde_json::Map<String, serde_json::Value>, FrameError> {
    let text = std::str::from_utf8(payload).map_err(|_| FrameError::PayloadNotUtf8)?;
    if text.starts_with('\u{feff}') {
        return Err(FrameError::PayloadNotObject);
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Object(object)) => Ok(object),
        _ => Err(FrameError::PayloadNotObject),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_a_big_endian_length_prefix() {
        assert_eq!(encode(b"{}").unwrap(), b"\0\0\0\x02{}");
    }

    #[test]
    fn refuses_an_empty_payload() {
        assert_eq!(
            encode(b"").unwrap_err(),
            FrameError::LengthOutOfBounds { length: 0 }
        );
    }

    #[test]
    fn decodes_what_it_encodes_and_reports_the_consumed_bytes() {
        let mut bytes = encode(b"{}").unwrap();
        bytes.extend_from_slice(b"rest");
        let frame = decode(&bytes).unwrap().unwrap();
        assert_eq!(frame.payload, b"{}");
        assert_eq!(frame.consumed, 6);
    }

    #[test]
    fn asks_for_more_bytes_when_a_frame_is_partial() {
        assert_eq!(decode(b"\0\0").unwrap(), None);
        assert_eq!(decode(b"\0\0\0\x05{}").unwrap(), None);
    }

    #[test]
    fn checks_the_prefix_before_the_payload() {
        let over = (MAX_FRAME_BYTES + 1).to_be_bytes();
        assert_eq!(
            decode(&over).unwrap_err(),
            FrameError::LengthOutOfBounds {
                length: MAX_FRAME_BYTES + 1
            }
        );
    }

    #[test]
    fn a_payload_is_one_object_without_a_byte_order_mark() {
        assert!(payload_object(b" {\"a\":1}\n").is_ok());
        assert_eq!(
            payload_object(b"[1]").unwrap_err(),
            FrameError::PayloadNotObject
        );
        assert_eq!(
            payload_object(b"{} {}").unwrap_err(),
            FrameError::PayloadNotObject
        );
        assert_eq!(
            payload_object("\u{feff}{}".as_bytes()).unwrap_err(),
            FrameError::PayloadNotObject
        );
        assert_eq!(
            payload_object(b"\xff").unwrap_err(),
            FrameError::PayloadNotUtf8
        );
    }
}
