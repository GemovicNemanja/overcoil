//! Bounded output capture: `ARCHITECTURE.md` §5.7 and the output data rules of
//! `spec/protocol/envelopes.md`.
//!
//! Each stream keeps at most [`CAPTURE_LIMIT`] bytes: the first half of that as it arrives, and
//! the last half once the stream ends, with one gap between them for the bytes that were not
//! kept. Chunks are cut so no UTF-8 sequence is split across two of them, and every data chunk
//! is at most [`MAX_CHUNK_BYTES`] long.
//!
//! Capture takes the stream after redaction ([`crate::redact`]), so offsets and byte counts count
//! the redacted stream, and a data piece says whether it holds any byte of a redaction marker.
//! Head bytes wait in [`Capture`] until a chunk fills or [`Capture::flush`] is called, which the
//! runner does [`FLUSH_DELAY`] after the first waiting byte arrived.

use std::collections::VecDeque;
use std::time::Duration;

/// The most bytes one stream keeps.
pub const CAPTURE_LIMIT: usize = 1024 * 1024;

/// The bytes kept from the start of a stream.
pub const HEAD_BYTES: usize = CAPTURE_LIMIT / 2;

/// The bytes kept from the end of a stream.
pub const TAIL_BYTES: usize = CAPTURE_LIMIT - HEAD_BYTES;

/// The longest data chunk, as the envelope schema bounds it.
pub const MAX_CHUNK_BYTES: usize = 65_536;

/// How long a captured byte may wait before it is sent: short enough that a person watching a
/// run sees a small write as it happens (well under the tenth of a second that reads as
/// immediate), long enough that a burst of small writes becomes one chunk and one store commit
/// rather than one per write.
pub const FLUSH_DELAY: Duration = Duration::from_millis(50);

/// The two output streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// A piece of captured output before it is numbered, or a gap where bytes were not kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// Kept bytes; `redacted` is true when any of them belongs to a redaction marker.
    Data {
        offset: u64,
        bytes: Vec<u8>,
        redacted: bool,
    },
    Gap {
        offset: u64,
        length: u64,
    },
}

/// How much of one stream was kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Summary {
    pub captured_bytes: u64,
    pub total_bytes: u64,
    pub truncated: bool,
}

/// The capture state of one stream.
#[derive(Debug)]
pub struct Capture {
    total: usize,
    /// Bytes inside the head budget not yet cut into a piece.
    pending: Vec<u8>,
    pending_offset: usize,
    /// The last [`TAIL_BYTES`] bytes past the head budget.
    tail: VecDeque<u8>,
    /// The stream ranges, start and end, that redaction markers occupy and a piece not yet cut
    /// may still hold, in order.
    marks: VecDeque<(usize, usize)>,
}

impl Default for Capture {
    fn default() -> Self {
        Self::new()
    }
}

impl Capture {
    pub fn new() -> Self {
        Self {
            total: 0,
            pending: Vec::new(),
            pending_offset: 0,
            tail: VecDeque::with_capacity(0),
            marks: VecDeque::new(),
        }
    }

    /// Takes bytes as they arrive and returns the pieces that are complete. `redacted` says the
    /// bytes are a redaction marker.
    pub fn push(&mut self, bytes: &[u8], redacted: bool) -> Vec<Piece> {
        if redacted && !bytes.is_empty() {
            self.marks.push_back((self.total, self.total + bytes.len()));
        }
        let head_room = HEAD_BYTES.saturating_sub(self.total);
        let (head, rest) = bytes.split_at(head_room.min(bytes.len()));
        self.pending.extend_from_slice(head);
        for byte in rest {
            if self.tail.len() == TAIL_BYTES {
                self.tail.pop_front();
            }
            self.tail.push_back(*byte);
        }
        self.total += bytes.len();
        let mut pieces = Vec::new();
        while self.pending.len() >= MAX_CHUNK_BYTES {
            let cut = cut_point(&self.pending, MAX_CHUNK_BYTES);
            pieces.push(self.take_pending(cut));
        }
        if self.total >= HEAD_BYTES && !self.pending.is_empty() {
            let cut = self.pending.len();
            pieces.push(self.take_pending(cut));
        }
        self.forget_marks();
        pieces
    }

    /// Whether head bytes are waiting to be sent.
    pub fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Sends the waiting head bytes now, as one piece, except the start of a UTF-8 sequence the
    /// next bytes may complete, which keeps waiting.
    pub fn flush(&mut self) -> Vec<Piece> {
        let cut = match std::str::from_utf8(&self.pending) {
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => self.pending.len(),
        };
        if cut == 0 {
            return Vec::new();
        }
        let piece = self.take_pending(cut);
        self.forget_marks();
        vec![piece]
    }

    /// The stream ended: the remaining head bytes, then the gap and the tail when there is one.
    pub fn finish(&mut self) -> Vec<Piece> {
        let mut pieces = Vec::new();
        if !self.pending.is_empty() {
            let cut = self.pending.len();
            pieces.push(self.take_pending(cut));
        }
        if self.total > HEAD_BYTES {
            let dropped = self.total - HEAD_BYTES - self.tail.len();
            if dropped > 0 {
                pieces.push(Piece::Gap {
                    offset: HEAD_BYTES as u64,
                    length: dropped as u64,
                });
            }
            let mut offset = HEAD_BYTES + dropped;
            let tail: Vec<u8> = self.tail.drain(..).collect();
            let mut rest = tail.as_slice();
            while !rest.is_empty() {
                let cut = if rest.len() > MAX_CHUNK_BYTES {
                    cut_point(rest, MAX_CHUNK_BYTES)
                } else {
                    rest.len()
                };
                let (piece, after) = rest.split_at(cut);
                pieces.push(Piece::Data {
                    offset: offset as u64,
                    bytes: piece.to_vec(),
                    redacted: self.marked(offset, cut),
                });
                offset += cut;
                rest = after;
            }
        }
        pieces
    }

    /// How much was kept, valid once the stream ended.
    pub fn summary(&self) -> Summary {
        Summary {
            captured_bytes: self.total.min(CAPTURE_LIMIT) as u64,
            total_bytes: self.total as u64,
            truncated: self.total > CAPTURE_LIMIT,
        }
    }

    fn take_pending(&mut self, cut: usize) -> Piece {
        let bytes: Vec<u8> = self.pending.drain(..cut).collect();
        let piece = Piece::Data {
            offset: self.pending_offset as u64,
            redacted: self.marked(self.pending_offset, cut),
            bytes,
        };
        self.pending_offset += cut;
        piece
    }

    /// Whether a marker overlaps the `length` bytes at `offset`.
    fn marked(&self, offset: usize, length: usize) -> bool {
        self.marks
            .iter()
            .any(|(from, to)| *from < offset + length && offset < *to)
    }

    /// Drops the marks no later piece can hold: those before both the waiting head bytes and
    /// the kept tail.
    fn forget_marks(&mut self) {
        let head = if self.pending.is_empty() {
            usize::MAX
        } else {
            self.pending_offset
        };
        let unsent = head.min(self.total - self.tail.len());
        while self.marks.front().is_some_and(|(_, to)| *to <= unsent) {
            self.marks.pop_front();
        }
    }
}

/// Where to cut `bytes` so the piece is at most `limit` long and ends on a UTF-8 boundary when
/// the bytes there are UTF-8. Binary bytes cut at the limit.
fn cut_point(bytes: &[u8], limit: usize) -> usize {
    let limit = limit.min(bytes.len());
    // A cut inside a multi-byte sequence leaves an incomplete tail; from_utf8 reports that as an
    // error with no error length, so the cut moves back to where the sequence began.
    match std::str::from_utf8(&bytes[..limit]) {
        Ok(_) => limit,
        Err(error) if error.error_len().is_none() && error.valid_up_to() > 0 => error.valid_up_to(),
        Err(_) => limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(pieces: &[Piece]) -> Vec<(u64, usize)> {
        pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Data { offset, bytes, .. } => Some((*offset, bytes.len())),
                Piece::Gap { .. } => None,
            })
            .collect()
    }

    #[test]
    fn small_streams_are_kept_whole() {
        let mut capture = Capture::new();
        assert!(capture.push(b"hel", false).is_empty());
        assert!(capture.push(b"lo", false).is_empty());
        let pieces = capture.finish();
        assert_eq!(
            pieces,
            vec![Piece::Data {
                offset: 0,
                bytes: b"hello".to_vec(),
                redacted: false
            }]
        );
        assert_eq!(
            capture.summary(),
            Summary {
                captured_bytes: 5,
                total_bytes: 5,
                truncated: false
            }
        );
    }

    #[test]
    fn chunks_never_split_a_utf8_sequence() {
        let mut capture = Capture::new();
        let mut bytes = vec![b'a'; MAX_CHUNK_BYTES - 1];
        bytes.extend_from_slice("\u{e9}".as_bytes());
        let pieces = capture.push(&bytes, false);
        assert_eq!(data(&pieces), vec![(0, MAX_CHUNK_BYTES - 1)]);
        let rest = capture.finish();
        assert_eq!(
            rest,
            vec![Piece::Data {
                offset: (MAX_CHUNK_BYTES - 1) as u64,
                bytes: "\u{e9}".as_bytes().to_vec(),
                redacted: false
            }]
        );
    }

    #[test]
    fn a_flood_keeps_the_head_and_the_tail_with_one_gap() {
        let mut capture = Capture::new();
        let total = CAPTURE_LIMIT + 1000;
        let mut all = Vec::new();
        for i in 0..total {
            all.push((i % 251) as u8);
        }
        let mut pieces = Vec::new();
        for chunk in all.chunks(70_000) {
            pieces.extend(capture.push(chunk, false));
        }
        pieces.extend(capture.finish());
        let head: Vec<u8> = pieces
            .iter()
            .take_while(|piece| matches!(piece, Piece::Data { .. }))
            .filter_map(|piece| match piece {
                Piece::Data { bytes, .. } => Some(bytes.clone()),
                Piece::Gap { .. } => None,
            })
            .flatten()
            .collect();
        assert_eq!(head, all[..HEAD_BYTES]);
        let gap = pieces
            .iter()
            .find(|piece| matches!(piece, Piece::Gap { .. }))
            .unwrap();
        assert_eq!(
            gap,
            &Piece::Gap {
                offset: HEAD_BYTES as u64,
                length: 1000
            }
        );
        let tail: Vec<u8> = pieces
            .iter()
            .skip_while(|piece| !matches!(piece, Piece::Gap { .. }))
            .filter_map(|piece| match piece {
                Piece::Data { bytes, .. } => Some(bytes.clone()),
                Piece::Gap { .. } => None,
            })
            .flatten()
            .collect();
        assert_eq!(tail, all[HEAD_BYTES + 1000..]);
        let first_tail_offset = pieces
            .iter()
            .skip_while(|piece| !matches!(piece, Piece::Gap { .. }))
            .nth(1)
            .and_then(|piece| match piece {
                Piece::Data { offset, .. } => Some(*offset),
                Piece::Gap { .. } => None,
            })
            .unwrap();
        assert_eq!(first_tail_offset, (HEAD_BYTES + 1000) as u64);
        assert!(pieces.iter().all(|piece| match piece {
            Piece::Data { bytes, .. } => bytes.len() <= MAX_CHUNK_BYTES && !bytes.is_empty(),
            Piece::Gap { length, .. } => *length > 0,
        }));
        assert_eq!(
            capture.summary(),
            Summary {
                captured_bytes: CAPTURE_LIMIT as u64,
                total_bytes: total as u64,
                truncated: true
            }
        );
    }

    #[test]
    fn a_stream_inside_the_limit_but_past_the_head_has_no_gap() {
        let mut capture = Capture::new();
        let bytes = vec![b'x'; HEAD_BYTES + 10];
        let mut pieces = capture.push(&bytes, false);
        pieces.extend(capture.finish());
        assert!(
            pieces
                .iter()
                .all(|piece| matches!(piece, Piece::Data { .. }))
        );
        let kept: usize = data(&pieces).iter().map(|(_, len)| len).sum();
        assert_eq!(kept, HEAD_BYTES + 10);
        assert!(!capture.summary().truncated);
    }

    #[test]
    fn a_flush_sends_what_waits_except_an_unfinished_utf8_sequence() {
        let mut capture = Capture::new();
        assert!(capture.push(b"one", false).is_empty());
        assert!(capture.waiting());
        assert_eq!(
            capture.flush(),
            vec![Piece::Data {
                offset: 0,
                bytes: b"one".to_vec(),
                redacted: false
            }]
        );
        assert!(!capture.waiting());
        assert!(capture.flush().is_empty());
        let e_acute = "\u{e9}".as_bytes();
        capture.push(&[b'a', e_acute[0]], false);
        assert_eq!(
            capture.flush(),
            vec![Piece::Data {
                offset: 3,
                bytes: b"a".to_vec(),
                redacted: false
            }]
        );
        assert!(capture.flush().is_empty(), "half a sequence keeps waiting");
        capture.push(&e_acute[1..], false);
        assert_eq!(
            capture.flush(),
            vec![Piece::Data {
                offset: 4,
                bytes: e_acute.to_vec(),
                redacted: false
            }]
        );
        let mut binary = Capture::new();
        binary.push(&[b'x', 0xff], false);
        assert_eq!(
            data(&binary.flush()),
            vec![(0, 2)],
            "binary bytes are not held"
        );
    }

    #[test]
    fn a_piece_holding_part_of_a_marker_is_marked_redacted() {
        let mut capture = Capture::new();
        capture.push(b"before ", false);
        let mut pieces = capture.flush();
        capture.push(b"[redacted]", true);
        capture.push(b" after", false);
        pieces.extend(capture.flush());
        capture.push(b"plain", false);
        pieces.extend(capture.finish());
        let flags: Vec<bool> = pieces
            .iter()
            .map(|piece| matches!(piece, Piece::Data { redacted: true, .. }))
            .collect();
        assert_eq!(flags, vec![false, true, false]);
        assert!(capture.marks.is_empty(), "marks already sent are forgotten");
    }

    #[test]
    fn a_marker_in_the_tail_or_cut_by_the_gap_is_marked() {
        let mut capture = Capture::new();
        let mut pieces = capture.push(&vec![b'x'; HEAD_BYTES - 4], false);
        pieces.extend(capture.push(b"[redacted]", true));
        pieces.extend(capture.push(&vec![b'y'; TAIL_BYTES + 100], false));
        pieces.extend(capture.push(b"[redacted]", true));
        pieces.extend(capture.push(b"z", false));
        pieces.extend(capture.finish());
        let marked: Vec<(u64, usize)> = pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Data {
                    offset,
                    bytes,
                    redacted: true,
                } => Some((*offset, bytes.len())),
                _ => None,
            })
            .collect();
        let last = pieces.last().unwrap();
        assert!(
            matches!(last, Piece::Data { redacted: true, bytes, .. } if bytes.ends_with(b"[redacted]z"))
        );
        assert_eq!(marked.len(), 2, "{marked:?}");
        assert_eq!(marked[0].0 as usize + marked[0].1, HEAD_BYTES);
        assert!(capture.marks.len() <= 2);
    }
}
