//! Locating the `format` crate's byte spans in a named source, as the protocol's spans and
//! diagnostics carry them (`spec/protocol/envelopes.md`): lines and columns from 1, columns in
//! Unicode scalar values from the start of the line, offsets in bytes.

use overcoil_catalogue::Entry;
use overcoil_engine::findings::{self, Finding};
use overcoil_format::TextCursor;
use overcoil_protocol::envelope::{Diagnostic, DiagnosticSeverity, Position, Span};

/// The position of a byte offset in `bytes`. An offset inside a multi-byte sequence or past the
/// end counts the scalar values that start before it.
pub fn position(bytes: &[u8], offset: u64) -> Position {
    let offset = usize::try_from(offset)
        .unwrap_or(usize::MAX)
        .min(bytes.len());
    let mut cursor = TextCursor::new();
    cursor.update(bytes.get(..offset).unwrap_or_default());
    at(&cursor)
}

/// The position after every byte a cursor counted.
pub fn at(cursor: &TextCursor) -> Position {
    Position {
        line: cursor.line(),
        column: cursor.column(),
        offset: cursor.offset(),
    }
}

/// A protocol span for a byte span in a named source.
pub fn span(source: &str, bytes: &[u8], byte_span: overcoil_format::ByteSpan) -> Span {
    Span {
        source: source.to_owned(),
        start: position(bytes, byte_span.start),
        end: position(bytes, byte_span.end),
    }
}

/// A protocol diagnostic for a format diagnostic located in a named source.
pub fn diagnostic(source: &str, bytes: &[u8], found: &overcoil_format::Diagnostic) -> Diagnostic {
    located(found, span(source, bytes, found.span))
}

/// A format diagnostic with its span located.
fn located(found: &overcoil_format::Diagnostic, span: Span) -> Diagnostic {
    Diagnostic {
        code: found.code.as_str().to_owned(),
        severity: found.severity.into(),
        message: found
            .message
            .clone()
            .unwrap_or_else(|| found.code.as_str().to_owned()),
        field: found.field.clone(),
        spans: vec![span],
    }
}

/// The position of a byte offset in a catalogue entry's file: in the bytes it holds, or, for an
/// offset at or past the end of a file it holds only in part, where the whole file ends.
pub fn entry_position(entry: &Entry, offset: u64) -> Position {
    match &entry.end {
        Some(end) if offset >= end.offset() => at(end),
        _ => position(&entry.bytes, offset),
    }
}

/// A protocol diagnostic for a format diagnostic located in a catalogue entry's file
/// ([`entry_position`]).
pub fn entry_diagnostic(
    source: &str,
    entry: &Entry,
    found: &overcoil_format::Diagnostic,
) -> Diagnostic {
    let span = Span {
        source: source.to_owned(),
        start: entry_position(entry, found.span.start),
        end: entry_position(entry, found.span.end),
    };
    located(found, span)
}

/// A protocol diagnostic for a finding `check` adds (`spec/environment/checks.md`), its span
/// located in a named source.
pub fn finding(source: &str, bytes: &[u8], found: Finding) -> Diagnostic {
    located_finding(found, |byte_span| span(source, bytes, byte_span))
}

/// A protocol diagnostic for a finding, its span located by `locate`.
pub fn located_finding(
    found: Finding,
    locate: impl Fn(overcoil_format::ByteSpan) -> Span,
) -> Diagnostic {
    Diagnostic {
        code: found.code,
        severity: match found.severity {
            findings::Severity::Warning => DiagnosticSeverity::Warning,
            findings::Severity::Note => DiagnosticSeverity::Note,
        },
        message: found.message,
        field: found.field,
        spans: vec![locate(found.span)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_lines_from_one_and_columns_in_scalar_values() {
        let bytes = "ab\n\u{e9}cd\n".as_bytes();
        assert_eq!(
            position(bytes, 0),
            Position {
                line: 1,
                column: 1,
                offset: 0
            }
        );
        assert_eq!(
            position(bytes, 5),
            Position {
                line: 2,
                column: 2,
                offset: 5
            }
        );
        assert_eq!(position(bytes, 99).offset, bytes.len() as u64);
        assert_eq!(position(bytes, 99).line, 3);
    }
}
