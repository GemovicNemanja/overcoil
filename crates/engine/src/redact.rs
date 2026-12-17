//! Output redaction: the redaction rule of `spec/protocol/envelopes.md` (Output data), applied
//! to one stream as its bytes arrive and before anything is kept (`ARCHITECTURE.md` §8.5).
//!
//! Every run of bytes covered by an occurrence of a known value becomes [`MARKER`]. Bytes that
//! could still begin an occurrence once more output arrives are held back, so a value split
//! across two writes, two reads or a pause in the output is found whole. Redaction is best
//! effort: a value the command transformed, such as encoded or reversed, is not recognized.

use std::sync::Arc;

/// What a covered run of bytes becomes.
pub const MARKER: &[u8] = b"[redacted]";

/// The values one run's output is redacted of: its sensitive inputs and its secret values. The
/// values never appear in `Debug`.
#[derive(Clone)]
pub struct Redaction {
    values: Arc<[Vec<u8>]>,
    /// The length of the longest value.
    longest: usize,
    /// Whether some value begins with the byte, so most bytes are passed over at one lookup.
    starts: Arc<[bool; 256]>,
}

impl std::fmt::Debug for Redaction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Redaction")
            .field("values", &self.values.len())
            .finish()
    }
}

impl Default for Redaction {
    fn default() -> Self {
        Self::none()
    }
}

impl Redaction {
    /// Redacts nothing.
    pub fn none() -> Self {
        Self::new(std::iter::empty::<&[u8]>())
    }

    /// Redacts every given value. An empty value matches nothing and is dropped, and so is a
    /// repeated one.
    pub fn new<I, V>(values: I) -> Self
    where
        I: IntoIterator<Item = V>,
        V: AsRef<[u8]>,
    {
        let mut kept: Vec<Vec<u8>> = values
            .into_iter()
            .map(|value| value.as_ref().to_vec())
            .filter(|value| !value.is_empty())
            .collect();
        kept.sort();
        kept.dedup();
        let mut starts = [false; 256];
        for value in &kept {
            if let Some(first) = value.first() {
                starts[usize::from(*first)] = true;
            }
        }
        Self {
            longest: kept.iter().map(Vec::len).max().unwrap_or(0),
            values: kept.into(),
            starts: Arc::new(starts),
        }
    }

    /// Whether there is nothing to redact.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// `text` whole, with every covered run replaced by [`MARKER`]: the redaction a result
    /// file's strings get (`spec/results/result-file.md`). A value is text, so a covered run
    /// begins and ends on character boundaries and the result is text too.
    pub fn redact_text(&self, text: &str) -> String {
        if self.is_empty() {
            return text.to_owned();
        }
        let mut redactor = self.redactor();
        let mut bytes = Vec::with_capacity(text.len());
        let mut after_marker = false;
        for segment in redactor
            .push(text.as_bytes())
            .into_iter()
            .chain(redactor.finish())
        {
            // A covered run the held bytes split is released as two markers; the text is whole,
            // so it gets one.
            if !(segment.redacted && after_marker) {
                bytes.extend_from_slice(&segment.bytes);
            }
            after_marker = segment.redacted;
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// The state for one stream.
    pub fn redactor(&self) -> Redactor {
        Redactor {
            redaction: self.clone(),
            context: Vec::new(),
            held: Vec::new(),
        }
    }

    /// The length of the longest value occurring at `at`, if any does.
    fn match_at(&self, bytes: &[u8], at: usize) -> Option<usize> {
        let rest = bytes.get(at..)?;
        let first = rest.first()?;
        if !self.starts[usize::from(*first)] {
            return None;
        }
        self.values
            .iter()
            .filter(|value| rest.starts_with(value))
            .map(Vec::len)
            .max()
    }

    /// Whether `rest` is the beginning of some value, and shorter than it: an occurrence that
    /// more bytes could complete.
    fn could_begin(&self, rest: &[u8]) -> bool {
        rest.first()
            .is_some_and(|first| self.starts[usize::from(*first)])
            && self
                .values
                .iter()
                .any(|value| value.len() > rest.len() && value.starts_with(rest))
    }
}

/// A run of redacted output: bytes the command wrote, or [`MARKER`] in place of covered ones.
#[derive(Clone, PartialEq, Eq)]
pub struct Segment {
    pub bytes: Vec<u8>,
    /// True when the segment is [`MARKER`].
    pub redacted: bool,
}

impl std::fmt::Debug for Segment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Segment")
            .field("bytes", &String::from_utf8_lossy(&self.bytes))
            .field("redacted", &self.redacted)
            .finish()
    }
}

/// Redaction state for one stream.
pub struct Redactor {
    redaction: Redaction,
    /// The last bytes already released, at most one shorter than the longest value, so an
    /// occurrence that began before the held bytes, inside a released marker, is still found
    /// when the held bytes turn out to complete it.
    context: Vec<u8>,
    /// Bytes not yet released, because they could begin an occurrence.
    held: Vec<u8>,
}

impl std::fmt::Debug for Redactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Redactor")
            .field("redaction", &self.redaction)
            .field("held", &self.held.len())
            .finish_non_exhaustive()
    }
}

impl Redactor {
    /// Takes bytes as they arrive and returns what can be released: every byte that can no
    /// longer become part of an occurrence, with each covered run replaced.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Segment> {
        if self.redaction.is_empty() {
            return raw(bytes);
        }
        self.held.extend_from_slice(bytes);
        self.release(false)
    }

    /// The stream ended: everything held is released, since no more bytes can complete an
    /// occurrence.
    pub fn finish(&mut self) -> Vec<Segment> {
        if self.redaction.is_empty() {
            return Vec::new();
        }
        self.release(true)
    }

    /// Whether bytes are held back.
    pub fn holding(&self) -> bool {
        !self.held.is_empty()
    }

    fn release(&mut self, ended: bool) -> Vec<Segment> {
        let mut work = std::mem::take(&mut self.context);
        let start = work.len();
        work.append(&mut self.held);
        let covered = self.covered(&work, start);
        let until = if ended {
            work.len()
        } else {
            self.hold_from(&work, start)
        };
        let mut segments = Vec::new();
        let mut at = start;
        for &(from, to) in covered.iter().take_while(|(from, _)| *from < until) {
            if at < from {
                segments.push(Segment {
                    bytes: work[at..from].to_vec(),
                    redacted: false,
                });
            }
            segments.push(Segment {
                bytes: MARKER.to_vec(),
                redacted: true,
            });
            at = to.min(until);
        }
        if at < until {
            segments.push(Segment {
                bytes: work[at..until].to_vec(),
                redacted: false,
            });
        }
        let keep = self.redaction.longest.saturating_sub(1);
        self.held = work.split_off(until);
        self.context = work.split_off(until.saturating_sub(keep));
        segments
    }

    /// The runs of `work` from `start` on that occurrences cover, in order, each run the union
    /// of occurrences that overlap or touch. An occurrence that began in the context counts
    /// from `start`.
    fn covered(&self, work: &[u8], start: usize) -> Vec<(usize, usize)> {
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for at in 0..work.len() {
            let Some(length) = self.redaction.match_at(work, at) else {
                continue;
            };
            let end = at + length;
            if end <= start {
                continue;
            }
            let from = at.max(start);
            match runs.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(end),
                _ => runs.push((from, end)),
            }
        }
        runs
    }

    /// Where the bytes that could still become part of an occurrence start: the first new
    /// position whose remaining bytes are a proper prefix of a value, or the end. A position
    /// already covered counts too, since a longer value may still begin there. No context
    /// position can qualify: it would have been held when it was new.
    fn hold_from(&self, work: &[u8], start: usize) -> usize {
        let window = work
            .len()
            .saturating_sub(self.redaction.longest.saturating_sub(1))
            .max(start);
        (window..work.len())
            .find(|at| self.redaction.could_begin(&work[*at..]))
            .unwrap_or(work.len())
    }
}

fn raw(bytes: &[u8]) -> Vec<Segment> {
    if bytes.is_empty() {
        Vec::new()
    } else {
        vec![Segment {
            bytes: bytes.to_vec(),
            redacted: false,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pushes each write and returns the text released after each, then after the end.
    fn released(values: &[&str], writes: &[&str]) -> (Vec<String>, String) {
        let mut redactor = Redaction::new(values).redactor();
        let mut text = String::new();
        let mut after = Vec::new();
        for write in writes {
            for segment in redactor.push(write.as_bytes()) {
                text.push_str(std::str::from_utf8(&segment.bytes).unwrap());
            }
            after.push(text.clone());
        }
        for segment in redactor.finish() {
            text.push_str(std::str::from_utf8(&segment.bytes).unwrap());
        }
        (after, text)
    }

    #[test]
    fn nothing_to_redact_passes_every_byte_at_once() {
        let redaction = Redaction::new(Vec::<String>::new());
        assert!(redaction.is_empty());
        let mut redactor = redaction.redactor();
        assert_eq!(
            redactor.push(b"abc"),
            vec![Segment {
                bytes: b"abc".to_vec(),
                redacted: false
            }]
        );
        assert!(redactor.finish().is_empty());
        assert!(Redaction::new([""]).is_empty());
    }

    #[test]
    fn a_long_output_holds_back_no_more_than_a_value_could_need() {
        let mut redactor = Redaction::new(["secret"]).redactor();
        let mut kept = 0;
        for _ in 0..1000 {
            let released: usize = redactor
                .push(b"sssss sssss ")
                .iter()
                .map(|segment| segment.bytes.len())
                .sum();
            kept += released;
        }
        assert!(!redactor.holding());
        assert_eq!(kept, 12_000);
        redactor.push(b"secre");
        assert!(redactor.holding());
        assert!(redactor.held.len() < "secret".len());
        assert!(redactor.context.len() < "secret".len());
    }

    #[test]
    fn text_is_redacted_whole() {
        let redaction = Redaction::new(["hunter2-fake", "\u{e9}t\u{e9}"]);
        assert_eq!(
            redaction.redact_text("a hunter2-fake b \u{e9}t\u{e9}"),
            "a [redacted] b [redacted]"
        );
        assert_eq!(redaction.redact_text("hunter2-fak"), "hunter2-fak");
        assert_eq!(Redaction::none().redact_text("x"), "x");
    }

    #[test]
    fn debug_never_shows_a_value_or_held_bytes() {
        let redaction = Redaction::new(["hunter2-fake"]);
        let mut redactor = redaction.redactor();
        redactor.push(b"hunter2-fa");
        let shown = format!("{redaction:?} {redactor:?}");
        assert!(!shown.contains("hunter"), "{shown}");
    }

    #[test]
    fn a_self_overlapping_value_repeated_is_covered_whatever_the_writes() {
        let stream = "xaaaaaaay";
        for cut in 0..=stream.len() {
            let (_, text) = released(&["aaa"], &[&stream[..cut], &stream[cut..]]);
            let unmarked = text.replace("[redacted]", "");
            assert!(!unmarked.contains('a'), "cut {cut}: {text}");
            assert!(
                text.starts_with('x') && text.ends_with('y'),
                "cut {cut}: {text}"
            );
        }
    }

    /// Streams of a small alphabet, where values overlap, repeat and share prefixes all the
    /// time, cut at random places: the bytes left between markers are always the ones the whole
    /// stream redacted at once leaves, so no cut exposes a byte of an occurrence.
    #[test]
    fn any_cuts_leave_the_same_bytes_as_the_whole_stream() {
        let mut seed: u64 = 0x5eed;
        let mut next = |bound: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % bound
        };
        let unmarked = |segments: Vec<Segment>| -> Vec<u8> {
            segments
                .into_iter()
                .filter(|segment| !segment.redacted)
                .flat_map(|segment| segment.bytes)
                .collect()
        };
        for _ in 0..3000 {
            let values: Vec<Vec<u8>> = (0..1 + next(3))
                .map(|_| (0..1 + next(4)).map(|_| b"abc"[next(3) as usize]).collect())
                .collect();
            let stream: Vec<u8> = (0..next(40)).map(|_| b"abcd"[next(4) as usize]).collect();
            let redaction = Redaction::new(&values);
            let mut whole = redaction.redactor();
            let mut expected = unmarked(whole.push(&stream));
            expected.extend(unmarked(whole.finish()));
            let mut cut = redaction.redactor();
            let mut got = Vec::new();
            let mut rest = stream.as_slice();
            while !rest.is_empty() {
                let (piece, after) = rest.split_at(1 + next(rest.len() as u64) as usize);
                got.extend(unmarked(cut.push(piece)));
                rest = after;
            }
            got.extend(unmarked(cut.finish()));
            assert_eq!(
                String::from_utf8_lossy(&got),
                String::from_utf8_lossy(&expected),
                "values {values:?}, stream {:?}",
                String::from_utf8_lossy(&stream)
            );
        }
    }
}
