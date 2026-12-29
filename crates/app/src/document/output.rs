//! Captured output into lines with every character that would draw as nothing, or change how the
//! text around it reads, escaped by the one rule the output log and the run confirmation share
//! (`spec/design/core-screens.md`, escaped characters): a control character other than line feed
//! and tab, the set the CLI's human mode escapes (`spec/protocol/cli.md`), and a byte that isn't
//! UTF-8, as `\xHH` per byte, and a format character, a default-ignorable code point or a line or
//! paragraph separator as `\u{hhhh}`. A redaction marker inside a chunk flagged `redacted`
//! becomes its own segment.

use overcoil_protocol::envelope::{Chunk, Encoding, REDACTION_MARKER, Stream};
use overcoil_protocol::escapes::is_invisible;

use super::{Block, Document, Line, Segment, bounded};
use crate::client::base64;

/// Renders one stream's chunks in sequence order. Data chunks are decoded and concatenated up to
/// the bound; a gap chunk becomes a [`Block::Gap`] between the lines before and after it. A
/// marker whose every byte came from a chunk flagged `redacted` becomes a
/// [`Segment::Redacted`]; the same text anywhere else is the command's own.
pub fn render_output(chunks: &[Chunk], stream: Stream) -> Document {
    let mut blocks = Vec::new();
    let mut pending: Vec<u8> = Vec::new();
    // Whether each pending byte came from a chunk flagged `redacted`.
    let mut flagged: Vec<bool> = Vec::new();
    let mut rendered_bytes = 0;
    let mut truncated = false;
    for chunk in chunks {
        match chunk {
            Chunk::Data {
                stream: chunk_stream,
                encoding,
                data,
                redacted,
                ..
            } if *chunk_stream == stream => {
                let bytes = match encoding {
                    Encoding::Utf8 => data.as_bytes().to_vec(),
                    Encoding::Base64 => base64::decode_standard(data).unwrap_or_default(),
                };
                if truncated {
                    continue;
                }
                let room = super::MAX_DOCUMENT_BYTES.saturating_sub(rendered_bytes);
                let kept = bytes.get(..room).unwrap_or(&bytes);
                truncated = kept.len() < bytes.len();
                rendered_bytes += kept.len();
                pending.extend_from_slice(kept);
                flagged.resize(pending.len(), *redacted);
            }
            Chunk::Gap {
                stream: chunk_stream,
                length,
                ..
            } if *chunk_stream == stream => {
                flush_lines(&mut blocks, &mut pending, &mut flagged);
                blocks.push(Block::Gap { bytes: *length });
            }
            Chunk::Data { .. } | Chunk::Gap { .. } => {}
        }
    }
    flush_lines(&mut blocks, &mut pending, &mut flagged);
    Document {
        blocks,
        rendered_bytes,
        truncated,
    }
}

/// Renders raw bytes, bounded, as one output block.
pub fn render_bytes(bytes: &[u8]) -> Document {
    let (bytes, truncated) = bounded(bytes);
    let mut blocks = Vec::new();
    let mut pending = bytes.to_vec();
    let mut flagged = vec![false; pending.len()];
    flush_lines(&mut blocks, &mut pending, &mut flagged);
    Document {
        blocks,
        rendered_bytes: bytes.len(),
        truncated,
    }
}

fn flush_lines(blocks: &mut Vec<Block>, pending: &mut Vec<u8>, flagged: &mut Vec<bool>) {
    if pending.is_empty() {
        return;
    }
    let bytes = std::mem::take(pending);
    let flagged = std::mem::take(flagged);
    let mut start = 0;
    let mut lines: Vec<Line> = bytes
        .split(|byte| *byte == b'\n')
        .map(|line| {
            let marks = flagged.get(start..start + line.len()).unwrap_or(&[]);
            start += line.len() + 1;
            marked_line(line, marks)
        })
        .collect();
    // A trailing line feed ends the last line; it does not start an empty one.
    if bytes.last() == Some(&b'\n') {
        lines.pop();
    }
    blocks.push(Block::Output { lines });
}

/// Escapes one line, with each redaction marker whose bytes all came from a flagged chunk as a
/// [`Segment::Redacted`] between the escaped pieces around it.
fn marked_line(bytes: &[u8], flagged: &[bool]) -> Line {
    if !flagged.contains(&true) {
        return escape_line(bytes);
    }
    let marker = REDACTION_MARKER.as_bytes();
    let mut segments = Vec::new();
    let (mut start, mut at) = (0, 0);
    while at + marker.len() <= bytes.len() {
        let end = at + marker.len();
        let is_marker = bytes.get(at..end) == Some(marker)
            && flagged
                .get(at..end)
                .is_some_and(|marks| marks.iter().all(|m| *m));
        if is_marker {
            segments.extend(escape_line(bytes.get(start..at).unwrap_or(&[])).segments);
            segments.push(Segment::Redacted {
                text: REDACTION_MARKER.to_owned(),
            });
            start = end;
            at = end;
        } else {
            at += 1;
        }
    }
    segments.extend(escape_line(bytes.get(start..).unwrap_or(&[])).segments);
    Line { segments }
}

/// Escapes one line of bytes into segments. Line feeds never appear inside a line.
pub fn escape_line(bytes: &[u8]) -> Line {
    let mut segments: Vec<Segment> = Vec::new();
    let mut text = String::new();
    let mut escaped = String::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                push_chars(valid, false, &mut segments, &mut text, &mut escaped);
                rest = &[];
            }
            Err(error) => {
                let valid_up_to = error.valid_up_to();
                if let Ok(valid) = std::str::from_utf8(rest.get(..valid_up_to).unwrap_or(&[])) {
                    push_chars(valid, false, &mut segments, &mut text, &mut escaped);
                }
                let bad = error.error_len().unwrap_or(rest.len() - valid_up_to);
                for byte in rest.get(valid_up_to..valid_up_to + bad).unwrap_or(&[]) {
                    push_escaped(
                        &format!("\\x{byte:02x}"),
                        &mut segments,
                        &mut text,
                        &mut escaped,
                    );
                }
                rest = rest.get(valid_up_to + bad..).unwrap_or(&[]);
            }
        }
    }
    close_segments(&mut segments, &mut text, &mut escaped);
    Line { segments }
}

/// `text` as segments, each character the rule sets apart in an escaped segment: a tab too when
/// `escape_tab`, which the output log keeps as it is and the run confirmation escapes.
pub(crate) fn escape_chars(text: &str, escape_tab: bool) -> Vec<Segment> {
    let mut segments = Vec::new();
    let (mut plain, mut escaped) = (String::new(), String::new());
    push_chars(text, escape_tab, &mut segments, &mut plain, &mut escaped);
    close_segments(&mut segments, &mut plain, &mut escaped);
    segments
}

/// `text` as the run confirmation writes it where it can't set the escapes apart, in a sentence
/// or a plain value: each character the rule sets apart, a tab and a line feed among them,
/// written as its escape in place.
pub(crate) fn escaped_text(text: &str) -> String {
    Line {
        segments: escape_chars(text, true),
    }
    .plain_text()
}

/// `text` as the output log writes a line of it, its escapes in place and a tab kept: what a
/// search compares, so a query pasted with a character the log escapes still finds its line.
pub(crate) fn log_text(text: &str) -> String {
    Line {
        segments: escape_chars(text, false),
    }
    .plain_text()
}

/// `text` with its line feeds kept, each line as the output log writes it.
pub(crate) fn log_lines(text: &str) -> String {
    text.split('\n')
        .map(log_text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The last line of `chunks` that holds more than blanks, of either stream, on one line: its
/// terminal control sequences gone, a tab as a space and every other hidden character written as
/// its escape. A carriage return starts its line again, as a progress line does. The chunks may
/// start inside a line, which then shows from there.
pub(crate) fn last_line(chunks: &[Chunk]) -> Option<String> {
    let mut found: Option<(u64, String)> = None;
    for stream in [Stream::Stdout, Stream::Stderr] {
        let mut bytes: Vec<u8> = Vec::new();
        // Where each chunk's bytes end, with its sequence number.
        let mut ends: Vec<(usize, u64)> = Vec::new();
        for chunk in chunks {
            match chunk {
                Chunk::Data {
                    stream: of,
                    seq,
                    encoding,
                    data,
                    ..
                } if *of == stream => {
                    match encoding {
                        Encoding::Utf8 => bytes.extend_from_slice(data.as_bytes()),
                        Encoding::Base64 => {
                            bytes.extend(base64::decode_standard(data).unwrap_or_default());
                        }
                    }
                    ends.push((bytes.len(), *seq));
                }
                Chunk::Gap { stream: of, .. } if *of == stream => bytes.push(b'\n'),
                Chunk::Data { .. } | Chunk::Gap { .. } => {}
            }
        }
        let mut end = bytes.len();
        for line in bytes.rsplit(|byte| matches!(byte, b'\n' | b'\r')) {
            let text = without_sequences(&String::from_utf8_lossy(line)).replace('\t', " ");
            let text = text.trim();
            if !text.is_empty() {
                let seq = ends
                    .iter()
                    .find(|(upto, _)| *upto >= end)
                    .map_or(0, |(_, seq)| *seq);
                if found.as_ref().is_none_or(|(held, _)| seq > *held) {
                    found = Some((seq, escaped_text(&cut(text))));
                }
                break;
            }
            end = end.saturating_sub(line.len() + 1);
        }
    }
    found.map(|(_, line)| line)
}

/// The most characters of a latest line the core gives, far more than its row shows.
const LATEST_CHARACTERS: usize = 300;

fn cut(text: &str) -> String {
    if text.chars().count() <= LATEST_CHARACTERS {
        return text.to_owned();
    }
    let mut kept: String = text.chars().take(LATEST_CHARACTERS - 1).collect();
    kept.push('\u{2026}');
    kept
}

/// `text` without its ECMA-48 control sequences: colors, cursor moves, and titles and links up to
/// their end.
fn without_sequences(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    while let Some(ch) = rest.next() {
        if ch != '\u{1b}' {
            kept.push(ch);
            continue;
        }
        match rest.next() {
            Some('[') => {
                for ch in rest.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&ch) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(ch) = rest.next() {
                    if ch == '\u{7}' {
                        break;
                    }
                    if ch == '\u{1b}' {
                        rest.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            // A two-character escape, with an intermediate byte before its final one.
            Some('\u{20}'..='\u{2f}') => {
                rest.next();
            }
            _ => {}
        }
    }
    kept
}

fn push_chars(
    valid: &str,
    escape_tab: bool,
    segments: &mut Vec<Segment>,
    text: &mut String,
    escaped: &mut String,
) {
    for ch in valid.chars() {
        if is_control(ch, escape_tab) {
            let mut buffer = [0u8; 4];
            let mut hex = String::new();
            for byte in ch.encode_utf8(&mut buffer).bytes() {
                hex.push_str(&format!("\\x{byte:02x}"));
            }
            push_escaped(&hex, segments, text, escaped);
        } else if is_invisible(ch) {
            push_escaped(
                &format!("\\u{{{:04x}}}", u32::from(ch)),
                segments,
                text,
                escaped,
            );
        } else {
            if !escaped.is_empty() {
                segments.push(Segment::Escaped {
                    text: std::mem::take(escaped),
                });
            }
            text.push(ch);
        }
    }
}

fn push_escaped(hex: &str, segments: &mut Vec<Segment>, text: &mut String, escaped: &mut String) {
    if !text.is_empty() {
        segments.push(Segment::Text {
            text: std::mem::take(text),
        });
    }
    escaped.push_str(hex);
}

fn close_segments(segments: &mut Vec<Segment>, text: &mut String, escaped: &mut String) {
    if !text.is_empty() {
        segments.push(Segment::Text {
            text: std::mem::take(text),
        });
    }
    if !escaped.is_empty() {
        segments.push(Segment::Escaped {
            text: std::mem::take(escaped),
        });
    }
}

/// C0 controls, `DEL`, and the C1 controls, a tab only when `escape_tab`. In the output log line
/// feeds are line breaks, so they never reach here.
fn is_control(ch: char, escape_tab: bool) -> bool {
    ch.is_control() && (escape_tab || ch != '\t')
}

/// One item of both streams rendered together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputItem {
    /// A line, and whether it was captured from standard error.
    Line { stderr: bool, line: Line },
    /// Bytes truncation removed from a stream.
    Gap { stderr: bool, bytes: u64 },
}

/// Both streams' lines in the order their chunks were captured: a line takes the place of the
/// chunk its first byte came from, so lines of one stream keep their order and the order between
/// the two is only as good as the chunks' sequence (`spec/protocol/envelopes.md`). At most
/// [`super::MAX_DOCUMENT_BYTES`] of both streams together are rendered; the second value says
/// whether more was captured. Escaping and redaction markers follow [`render_output`].
pub fn render_interleaved(chunks: &[Chunk]) -> (Vec<OutputItem>, bool) {
    struct Pending {
        bytes: Vec<u8>,
        flagged: Vec<bool>,
        /// The sequence number of the chunk the pending line's first byte came from.
        start: u64,
    }
    let mut ordered: Vec<&Chunk> = chunks.iter().collect();
    ordered.sort_by_key(|chunk| match chunk {
        Chunk::Data { seq, .. } | Chunk::Gap { seq, .. } => *seq,
    });
    let mut pending = [
        Pending {
            bytes: Vec::new(),
            flagged: Vec::new(),
            start: 0,
        },
        Pending {
            bytes: Vec::new(),
            flagged: Vec::new(),
            start: 0,
        },
    ];
    // Each item with the sequence number it is placed by, in the order it was made.
    let mut items: Vec<(u64, OutputItem)> = Vec::new();
    let mut rendered = 0usize;
    let mut truncated = false;
    let index = |stream: Stream| usize::from(stream == Stream::Stderr);
    let flush = |pending: &mut Pending, stderr: bool, items: &mut Vec<(u64, OutputItem)>| {
        if pending.bytes.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut pending.bytes);
        let flagged = std::mem::take(&mut pending.flagged);
        items.push((
            pending.start,
            OutputItem::Line {
                stderr,
                line: marked_line(&bytes, &flagged),
            },
        ));
    };
    for chunk in ordered {
        match chunk {
            Chunk::Data {
                stream,
                seq,
                encoding,
                data,
                redacted,
                ..
            } => {
                if truncated {
                    continue;
                }
                let bytes = match encoding {
                    Encoding::Utf8 => data.as_bytes().to_vec(),
                    Encoding::Base64 => base64::decode_standard(data).unwrap_or_default(),
                };
                let room = super::MAX_DOCUMENT_BYTES.saturating_sub(rendered);
                let kept = bytes.get(..room).unwrap_or(&bytes);
                truncated = kept.len() < bytes.len();
                rendered += kept.len();
                let stderr = *stream == Stream::Stderr;
                let Some(state) = pending.get_mut(index(*stream)) else {
                    continue;
                };
                for byte in kept {
                    if state.bytes.is_empty() && state.flagged.is_empty() {
                        state.start = *seq;
                    }
                    if *byte == b'\n' {
                        let line = std::mem::take(&mut state.bytes);
                        let flagged = std::mem::take(&mut state.flagged);
                        items.push((
                            state.start,
                            OutputItem::Line {
                                stderr,
                                line: marked_line(&line, &flagged),
                            },
                        ));
                    } else {
                        state.bytes.push(*byte);
                        state.flagged.push(*redacted);
                    }
                }
            }
            Chunk::Gap {
                stream,
                seq,
                length,
                ..
            } => {
                let stderr = *stream == Stream::Stderr;
                if let Some(state) = pending.get_mut(index(*stream)) {
                    flush(state, stderr, &mut items);
                }
                items.push((
                    *seq,
                    OutputItem::Gap {
                        stderr,
                        bytes: *length,
                    },
                ));
            }
        }
    }
    for (position, state) in pending.iter_mut().enumerate() {
        flush(state, position == 1, &mut items);
    }
    // A stable sort keeps each stream's lines in their order when they share a chunk's place.
    items.sort_by_key(|(seq, _)| *seq);
    (items.into_iter().map(|(_, item)| item).collect(), truncated)
}
