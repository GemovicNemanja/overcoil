//! Line bounds over the original file bytes, for spans.
//!
//! A line terminator is LF or CRLF; a line's content excludes it. Positions are byte offsets, and
//! the bytes have passed the encoding stage, so a CR is always followed by LF.

/// The content bounds of the line containing `pos`. At the end of the file the line is empty.
pub(crate) fn line_bounds(bytes: &[u8], pos: usize) -> (usize, usize) {
    let pos = pos.min(bytes.len());
    let start = bytes
        .get(..pos)
        .and_then(|before| before.iter().rposition(|&b| b == b'\n'))
        .map_or(0, |lf| lf + 1);
    let after = bytes.get(pos..).unwrap_or(&[]);
    let mut end = after
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |lf| pos + lf);
    if end > start && bytes.get(end - 1) == Some(&b'\r') {
        end -= 1;
    }
    (start, end)
}

/// The start of the line after the one containing `pos`, or the file's length.
pub(crate) fn next_line_start(bytes: &[u8], pos: usize) -> usize {
    let (_, end) = line_bounds(bytes, pos);
    match bytes.get(end) {
        Some(b'\r') => (end + 2).min(bytes.len()),
        Some(b'\n') => end + 1,
        _ => bytes.len(),
    }
}

/// Whether a line's content is only spaces and tabs.
pub(crate) fn is_blank(content: &[u8]) -> bool {
    content.iter().all(|&b| b == b' ' || b == b'\t')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_exclude_terminators_of_both_kinds() {
        let text = b"ab\r\ncd\nef";
        assert_eq!(line_bounds(text, 0), (0, 2));
        assert_eq!(line_bounds(text, 2), (0, 2));
        assert_eq!(line_bounds(text, 3), (0, 2));
        assert_eq!(line_bounds(text, 4), (4, 6));
        assert_eq!(line_bounds(text, 7), (7, 9));
        assert_eq!(line_bounds(text, 9), (7, 9));
        assert_eq!(line_bounds(b"ab\n", 3), (3, 3));
        assert_eq!(next_line_start(text, 0), 4);
        assert_eq!(next_line_start(text, 4), 7);
        assert_eq!(next_line_start(text, 7), 9);
        assert_eq!(line_bounds(b"", 0), (0, 0));
        assert!(is_blank(b" \t"));
        assert!(!is_blank(b" x"));
    }
}
