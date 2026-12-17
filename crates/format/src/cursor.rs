//! The line and column after a run of bytes, as `spec/protocol/envelopes.md` counts a span's
//! position: lines and columns from 1, a line ending at each LF, columns in Unicode scalar values
//! from the start of the line, where each maximal ill-formed sequence counts as one replacement
//! character, as lossy UTF-8 decoding gives it. The bytes may arrive in pieces, so a caller that
//! never holds a file whole still finds where it ends.

/// Counts the position after the bytes added so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextCursor {
    offset: u64,
    /// LFs seen.
    newlines: u64,
    /// Scalar values, or replacement characters, since the last LF.
    columns: u64,
    /// The start of a UTF-8 sequence the last piece ended inside, which the next piece may
    /// complete.
    pending: Vec<u8>,
}

impl TextCursor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the next piece of the bytes.
    pub fn update(&mut self, bytes: &[u8]) {
        self.offset = self.offset.saturating_add(bytes.len() as u64);
        if self.pending.is_empty() {
            self.count(bytes);
        } else {
            let mut joined = std::mem::take(&mut self.pending);
            joined.extend_from_slice(bytes);
            self.count(&joined);
        }
    }

    fn count(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.utf8_chunks().peekable();
        while let Some(chunk) = chunks.next() {
            for character in chunk.valid().chars() {
                if character == '\n' {
                    self.newlines += 1;
                    self.columns = 0;
                } else {
                    self.columns += 1;
                }
            }
            let invalid = chunk.invalid();
            if invalid.is_empty() {
                continue;
            }
            // An unfinished sequence at the very end may still be completed.
            let unfinished = chunks.peek().is_none()
                && std::str::from_utf8(invalid).is_err_and(|error| error.error_len().is_none());
            if unfinished {
                self.pending = invalid.to_vec();
            } else {
                self.columns += 1;
            }
        }
    }

    /// The byte offset after every byte added.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// The line after every byte added, from 1.
    pub fn line(&self) -> u64 {
        self.newlines + 1
    }

    /// The column after every byte added, from 1; an unfinished sequence at the end counts as
    /// the one character it starts.
    pub fn column(&self) -> u64 {
        self.columns + u64::from(!self.pending.is_empty()) + 1
    }
}
