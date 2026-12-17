//! The inert document model: what a shell draws with its native text system, never markup.
//!
//! Two renderers produce a [`Document`]: [`markdown`] for a command file's prose and
//! [`output`] for captured output. Both are bounded: at most [`MAX_DOCUMENT_BYTES`] of input is
//! rendered and the rest is reported as truncated; containers nest at most [`MAX_DEPTH`] deep;
//! every span, line and block holds at least one byte of input or closes one, so the number of
//! nodes never exceeds the number of input bytes plus the number of blocks; and each renderer
//! makes one pass over the input, so time is linear in its size.
//!
//! Nothing here is active. Raw HTML in Markdown becomes text, images become their alternative
//! text, and a link becomes a [`LinkAction`] a shell performs through an explicit native action
//! only when the person asks.

pub mod markdown;
pub mod output;

use serde::{Deserialize, Serialize};

pub use markdown::render_markdown;
pub use output::{OutputItem, escape_line, render_interleaved, render_output};

/// The most input a renderer reads: 1 MiB, the capture and command file limit.
pub const MAX_DOCUMENT_BYTES: usize = 1_048_576;

/// Block quotes and lists nest at most this deep; deeper content joins the enclosing container.
pub const MAX_DEPTH: usize = 32;

/// A rendered document.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, uniffi::Record)]
pub struct Document {
    pub blocks: Vec<Block>,
    /// How many input bytes were rendered.
    pub rendered_bytes: usize,
    /// True when the input exceeded [`MAX_DOCUMENT_BYTES`] and only the first part was rendered.
    pub truncated: bool,
}

/// One block of a document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Block {
    Heading {
        level: u8,
        spans: Vec<Span>,
    },
    Paragraph {
        spans: Vec<Span>,
    },
    /// A fenced or indented code block. `language` is the fence's info string, when it has one.
    Code {
        language: Option<String>,
        lines: Vec<Line>,
    },
    List {
        ordered: bool,
        items: Vec<Vec<Block>>,
    },
    Quote {
        blocks: Vec<Block>,
    },
    Rule,
    /// Captured output: one line per entry, with control sequences and invisible characters
    /// escaped.
    Output {
        lines: Vec<Line>,
    },
    /// Bytes truncation removed from a captured stream.
    Gap {
        bytes: u64,
    },
}

/// One line of monospaced content, as segments of ordinary text and escaped characters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, uniffi::Record)]
pub struct Line {
    pub segments: Vec<Segment>,
}

/// A run of characters in a line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Segment {
    Text {
        text: String,
    },
    /// A control character, C1 control, escape sequence or invalid byte, written as `\xHH` per
    /// byte, or a format character or another that draws as nothing, written as `\u{hhhh}`
    /// (`spec/design/core-screens.md`, escaped characters). A shell shows it as text and never
    /// interprets it.
    Escaped {
        text: String,
    },
    /// A redaction marker inside a chunk the runtime flagged as redacted: the text redaction
    /// wrote in place of a known value. A shell draws it dimmed.
    Redacted {
        text: String,
    },
}

/// A run of inline text with one style.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, uniffi::Record)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    /// Present when the span is a link. The shell draws it as one and performs the action only
    /// when the person activates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkAction>,
}

impl Span {
    /// A plain span.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

/// What activating a link does. Only `http`, `https` and `mailto` destinations become actions;
/// any other destination is shown as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LinkAction {
    OpenUrl { url: String },
}

impl Document {
    /// The document's text with no styling, for searching and for tests.
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for block in &self.blocks {
            block.write_plain(&mut out);
        }
        out
    }
}

impl Line {
    /// The line's text as it is shown: escapes and redaction markers as written.
    pub fn plain_text(&self) -> String {
        self.segments
            .iter()
            .map(|segment| match segment {
                Segment::Text { text } | Segment::Escaped { text } | Segment::Redacted { text } => {
                    text.as_str()
                }
            })
            .collect()
    }
}

impl Block {
    fn write_plain(&self, out: &mut String) {
        match self {
            Self::Heading { spans, .. } | Self::Paragraph { spans } => {
                for span in spans {
                    out.push_str(&span.text);
                }
                out.push('\n');
            }
            Self::Code { lines, .. } | Self::Output { lines } => {
                for line in lines {
                    out.push_str(&line.plain_text());
                    out.push('\n');
                }
            }
            Self::List { items, .. } => {
                for item in items {
                    for block in item {
                        block.write_plain(out);
                    }
                }
            }
            Self::Quote { blocks } => {
                for block in blocks {
                    block.write_plain(out);
                }
            }
            Self::Rule => out.push('\n'),
            Self::Gap { bytes } => {
                out.push_str(&format!("[{bytes} bytes omitted]\n"));
            }
        }
    }
}

/// Cuts input to the rendering bound. Returns the part to render and whether anything was cut.
/// A cut never splits a UTF-8 sequence: it moves back to the previous character boundary.
pub(crate) fn bounded(input: &[u8]) -> (&[u8], bool) {
    if input.len() <= MAX_DOCUMENT_BYTES {
        return (input, false);
    }
    let mut end = MAX_DOCUMENT_BYTES;
    while end > 0 && input.get(end).is_some_and(|byte| (*byte & 0xC0) == 0x80) {
        end -= 1;
    }
    (input.get(..end).unwrap_or(input), true)
}
