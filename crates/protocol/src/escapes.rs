//! The characters a person's surfaces write as escapes (`spec/design/core-screens.md`, escaped
//! characters), so text a client, a command or a file wrote never hides or reorders what is
//! around it. The app sets them apart in its documents; the runtime writes them in place in a
//! notification.

/// The code points outside the control characters that draw as nothing or change how the text
/// around them reads: general category `Cf` and the `Default_Ignorable_Code_Point` property of
/// Unicode 17.0, merged, with the line and paragraph separators U+2028 and U+2029. They hold the
/// zero-width characters, the byte-order mark, the bidirectional marks, embeddings, overrides
/// and isolates, the variation selectors and the tag characters; a bidirectional override can
/// make an argument read in an order it doesn't hold.
const INVISIBLE: [(char, char); 25] = [
    ('\u{00ad}', '\u{00ad}'),
    ('\u{034f}', '\u{034f}'),
    ('\u{0600}', '\u{0605}'),
    ('\u{061c}', '\u{061c}'),
    ('\u{06dd}', '\u{06dd}'),
    ('\u{070f}', '\u{070f}'),
    ('\u{0890}', '\u{0891}'),
    ('\u{08e2}', '\u{08e2}'),
    ('\u{115f}', '\u{1160}'),
    ('\u{17b4}', '\u{17b5}'),
    ('\u{180b}', '\u{180f}'),
    ('\u{200b}', '\u{200f}'),
    ('\u{2028}', '\u{202e}'),
    ('\u{2060}', '\u{206f}'),
    ('\u{3164}', '\u{3164}'),
    ('\u{fe00}', '\u{fe0f}'),
    ('\u{feff}', '\u{feff}'),
    ('\u{ffa0}', '\u{ffa0}'),
    ('\u{fff0}', '\u{fffb}'),
    ('\u{110bd}', '\u{110bd}'),
    ('\u{110cd}', '\u{110cd}'),
    ('\u{13430}', '\u{1343f}'),
    ('\u{1bca0}', '\u{1bca3}'),
    ('\u{1d173}', '\u{1d17a}'),
    ('\u{e0000}', '\u{e0fff}'),
];

/// Whether `ch` draws as nothing or changes how the text around it reads, control characters
/// apart.
pub fn is_invisible(ch: char) -> bool {
    !ch.is_ascii()
        && INVISIBLE
            .iter()
            .any(|(low, high)| (*low..=*high).contains(&ch))
}

/// `text` with every control and invisible character written as its escape in place: a control
/// one `\\xHH` per UTF-8 byte, any other `\\u{hhhh}`.
pub fn escaped(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() {
            let mut buffer = [0u8; 4];
            for byte in ch.encode_utf8(&mut buffer).bytes() {
                shown.push_str(&format!("\\x{byte:02x}"));
            }
        } else if is_invisible(ch) {
            shown.push_str(&format!("\\u{{{:04x}}}", u32::from(ch)));
        } else {
            shown.push(ch);
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_characters_are_written_as_escapes() {
        assert_eq!(
            escaped("a\u{200b}b\u{202e}c\u{85}d\te \u{2019}"),
            "a\\u{200b}b\\u{202e}c\\xc2\\x85d\\x09e \u{2019}"
        );
    }
}
