//! The document model: Markdown and captured output into inert trees, bounded.
//!
//! The 1 MiB inputs are the `generate` cases of the format and results fixtures, so the bound
//! is exercised on bytes the contracts already pin.

use std::time::Instant;

use overcoil_app::document::output::render_bytes;
use overcoil_app::document::{
    Block, LinkAction, MAX_DEPTH, MAX_DOCUMENT_BYTES, OutputItem, Segment, escape_line,
    render_interleaved, render_markdown, render_output,
};
use overcoil_fixtures::Manifest;
use overcoil_protocol::envelope::{Chunk, Encoding, REDACTION_MARKER, Stream};

#[expect(clippy::panic, reason = "fails the test on an unexpected marker")]
fn text_of(segments: &[Segment]) -> Vec<(bool, String)> {
    segments
        .iter()
        .map(|segment| match segment {
            Segment::Text { text } => (false, text.clone()),
            Segment::Escaped { text } => (true, text.clone()),
            Segment::Redacted { text } => panic!("an unexpected redaction marker: {text}"),
        })
        .collect()
}

#[test]
fn markdown_becomes_blocks_and_spans_with_link_actions() {
    let document = render_markdown(
        b"# Title\n\nA *soft* **claim** with `code` and a [link](https://example.test/x) and a [file](file:///etc/passwd).\n\n- one\n- two\n\n> quoted\n\n---\n\n```bash\nset -e\necho hi\n```\n",
    );
    assert!(!document.truncated);
    let Block::Heading { level, spans } = &document.blocks[0] else {
        panic!("expected a heading");
    };
    assert_eq!(*level, 1);
    assert_eq!(spans[0].text, "Title");
    let Block::Paragraph { spans } = &document.blocks[1] else {
        panic!("expected a paragraph");
    };
    let italic = spans.iter().find(|span| span.italic).unwrap();
    assert_eq!(italic.text, "soft");
    let bold = spans.iter().find(|span| span.bold).unwrap();
    assert_eq!(bold.text, "claim");
    let code = spans.iter().find(|span| span.code).unwrap();
    assert_eq!(code.text, "code");
    let link = spans.iter().find(|span| span.link.is_some()).unwrap();
    assert_eq!(link.text, "link");
    assert_eq!(
        link.link,
        Some(LinkAction::OpenUrl {
            url: "https://example.test/x".to_owned()
        })
    );
    let file = spans
        .iter()
        .find(|span| span.text.contains("file"))
        .unwrap();
    assert_eq!(
        file.link, None,
        "a file: destination is text, never an action"
    );
    assert!(
        !document.plain_text().contains("file:///"),
        "the destination is dropped"
    );
    let Block::List { ordered, items } = &document.blocks[2] else {
        panic!("expected a list");
    };
    assert!(!ordered);
    assert_eq!(items.len(), 2);
    assert!(matches!(&document.blocks[3], Block::Quote { blocks } if blocks.len() == 1));
    assert_eq!(document.blocks[4], Block::Rule);
    let Block::Code { language, lines } = &document.blocks[5] else {
        panic!("expected a code block");
    };
    assert_eq!(language.as_deref(), Some("bash"));
    assert_eq!(lines.len(), 2);
    assert_eq!(
        text_of(&lines[1].segments),
        vec![(false, "echo hi".to_owned())]
    );
}

#[test]
fn markup_and_images_never_become_active_content() {
    let document = render_markdown(
        b"<script>alert(1)</script>\n\nText with <b>inline</b> and ![alt text](https://example.test/i.png).\n",
    );
    let plain = document.plain_text();
    assert!(plain.contains("<script>alert(1)</script>"));
    assert!(plain.contains("<b>inline</b>"));
    assert!(plain.contains("[image: https://example.test/i.png]"));
    for block in &document.blocks {
        if let Block::Paragraph { spans } = block {
            assert!(spans.iter().all(|span| span.link.is_none()));
        }
    }
}

#[test]
fn nesting_is_bounded_without_losing_text() {
    let mut deep = String::new();
    for _ in 0..(MAX_DEPTH * 2) {
        deep.push_str("> ");
    }
    deep.push_str("innermost\n");
    let document = render_markdown(deep.as_bytes());
    let mut depth = 0;
    let mut block = document.blocks.first().unwrap();
    while let Block::Quote { blocks } = block {
        depth += 1;
        block = blocks.first().unwrap();
    }
    assert!(depth <= MAX_DEPTH, "depth {depth}");
    assert!(document.plain_text().contains("innermost"));
}

#[test]
fn a_one_mebibyte_command_file_renders_within_the_bound() {
    let manifest = Manifest::load("format", "valid").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "file-size-at-limit")
        .unwrap();
    let bytes = manifest.input_bytes(case.input().unwrap()).unwrap();
    assert_eq!(bytes.len(), MAX_DOCUMENT_BYTES);
    let started = Instant::now();
    let document = render_markdown(&bytes);
    let elapsed = started.elapsed();
    assert!(!document.truncated);
    assert_eq!(document.rendered_bytes, MAX_DOCUMENT_BYTES);
    assert!(elapsed.as_secs() < 30, "rendering took {elapsed:?}");
    let nodes: usize = document.blocks.iter().map(node_count).sum();
    assert!(
        nodes <= MAX_DOCUMENT_BYTES + document.blocks.len(),
        "{nodes} nodes"
    );

    let mut over = bytes.clone();
    over.push(b'x');
    let document = render_markdown(&over);
    assert!(document.truncated);
    assert_eq!(document.rendered_bytes, MAX_DOCUMENT_BYTES);
}

fn node_count(block: &Block) -> usize {
    match block {
        Block::Heading { spans, .. } | Block::Paragraph { spans } => 1 + spans.len(),
        Block::Code { lines, .. } | Block::Output { lines } => {
            1 + lines.iter().map(|line| line.segments.len()).sum::<usize>()
        }
        Block::List { items, .. } => 1 + items.iter().flatten().map(node_count).sum::<usize>(),
        Block::Quote { blocks } => 1 + blocks.iter().map(node_count).sum::<usize>(),
        Block::Rule | Block::Gap { .. } => 1,
    }
}

#[test]
fn control_sequences_are_escaped_and_never_interpreted() {
    let line = escape_line(b"plain\ttab\x1b[31mred\x1b[0m bell\x07 del\x7f c1\xc2\x85 bad\xff end");
    assert_eq!(
        text_of(&line.segments),
        vec![
            (false, "plain\ttab".to_owned()),
            (true, "\\x1b".to_owned()),
            (false, "[31mred".to_owned()),
            (true, "\\x1b".to_owned()),
            (false, "[0m bell".to_owned()),
            (true, "\\x07".to_owned()),
            (false, " del".to_owned()),
            (true, "\\x7f".to_owned()),
            (false, " c1".to_owned()),
            (true, "\\xc2\\x85".to_owned()),
            (false, " bad".to_owned()),
            (true, "\\xff".to_owned()),
            (false, " end".to_owned()),
        ]
    );
}

/// The edges of the set the log escapes (`spec/design/core-screens.md`, escaped characters):
/// the ends of each range escaped, `\xHH` per byte for a control character and `\u{hhhh}` for
/// the rest, and the code point just outside each end drawn as it is, as combining marks and
/// spaces are. The cases are written out, never read from the escaper's table, so a range that
/// moves fails one.
#[test]
fn each_range_of_escaped_characters_ends_where_the_rule_says() {
    let escaped: [(u32, &str); 47] = [
        (0x0000, "\\x00"),
        (0x001f, "\\x1f"),
        (0x007f, "\\x7f"),
        (0x0080, "\\xc2\\x80"),
        (0x009f, "\\xc2\\x9f"),
        (0x00ad, "\\u{00ad}"),
        (0x034f, "\\u{034f}"),
        (0x0600, "\\u{0600}"),
        (0x0605, "\\u{0605}"),
        (0x061c, "\\u{061c}"),
        (0x06dd, "\\u{06dd}"),
        (0x070f, "\\u{070f}"),
        (0x0890, "\\u{0890}"),
        (0x0891, "\\u{0891}"),
        (0x08e2, "\\u{08e2}"),
        (0x115f, "\\u{115f}"),
        (0x1160, "\\u{1160}"),
        (0x17b4, "\\u{17b4}"),
        (0x17b5, "\\u{17b5}"),
        (0x180b, "\\u{180b}"),
        (0x180f, "\\u{180f}"),
        (0x200b, "\\u{200b}"),
        (0x200f, "\\u{200f}"),
        (0x2028, "\\u{2028}"),
        (0x202e, "\\u{202e}"),
        (0x2060, "\\u{2060}"),
        (0x2066, "\\u{2066}"),
        (0x206f, "\\u{206f}"),
        (0x3164, "\\u{3164}"),
        (0xfe00, "\\u{fe00}"),
        (0xfe0f, "\\u{fe0f}"),
        (0xfeff, "\\u{feff}"),
        (0xffa0, "\\u{ffa0}"),
        (0xfff0, "\\u{fff0}"),
        (0xfffb, "\\u{fffb}"),
        (0x110bd, "\\u{110bd}"),
        (0x110cd, "\\u{110cd}"),
        (0x13430, "\\u{13430}"),
        (0x1343f, "\\u{1343f}"),
        (0x1bca0, "\\u{1bca0}"),
        (0x1bca3, "\\u{1bca3}"),
        (0x1d173, "\\u{1d173}"),
        (0x1d17a, "\\u{1d17a}"),
        (0xe0000, "\\u{e0000}"),
        (0xe0001, "\\u{e0001}"),
        (0xe007f, "\\u{e007f}"),
        (0xe0fff, "\\u{e0fff}"),
    ];
    let kept: [u32; 52] = [
        0x0020, 0x007e, 0x00a0, 0x00ac, 0x00ae, 0x0300, 0x0301, 0x034e, 0x0350, 0x05ff, 0x0606,
        0x061b, 0x061d, 0x06dc, 0x06de, 0x070e, 0x0710, 0x088f, 0x0892, 0x08e1, 0x08e3, 0x115e,
        0x1161, 0x17b3, 0x17b6, 0x180a, 0x1810, 0x200a, 0x2010, 0x2027, 0x202f, 0x205f, 0x2070,
        0x20e3, 0x3163, 0x3165, 0xfdff, 0xfe10, 0xfefe, 0xff00, 0xff9f, 0xffa1, 0xffef, 0xfffc,
        0x110bc, 0x110be, 0x110cc, 0x110ce, 0x1342f, 0x13440, 0x1d172, 0xe1000,
    ];
    for (code, expected) in escaped {
        let ch = char::from_u32(code).unwrap();
        let line = escape_line(format!("a{ch}b").as_bytes());
        assert_eq!(
            text_of(&line.segments),
            vec![
                (false, "a".to_owned()),
                (true, expected.to_owned()),
                (false, "b".to_owned()),
            ],
            "U+{code:04X}"
        );
    }
    for code in kept.into_iter().chain([0x1bc9f, 0x1bca4, 0x1d17b, 0xdffff]) {
        let text = format!("a{}b", char::from_u32(code).unwrap());
        let line = escape_line(text.as_bytes());
        assert_eq!(
            text_of(&line.segments),
            vec![(false, text.clone())],
            "U+{code:04X}"
        );
    }
}

/// A bidirectional override can't make an argument read in an order it doesn't hold, a joined
/// emoji shows its parts with the joiner escaped between them, and characters set apart side by
/// side share one escaped segment, while a combining mark stays on its letter.
#[test]
fn invisible_characters_are_shown_where_they_sit() {
    let cases: [(&str, Vec<(bool, &str)>); 5] = [
        (
            "invoice\u{202e}fdp.exe",
            vec![(false, "invoice"), (true, "\\u{202e}"), (false, "fdp.exe")],
        ),
        (
            "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
            vec![
                (false, "\u{1f468}"),
                (true, "\\u{200d}"),
                (false, "\u{1f469}"),
                (true, "\\u{200d}"),
                (false, "\u{1f467}"),
            ],
        ),
        (
            "\u{2066}\u{202e}x\u{2069}\u{feff}",
            vec![
                (true, "\\u{2066}\\u{202e}"),
                (false, "x"),
                (true, "\\u{2069}\\u{feff}"),
            ],
        ),
        (
            "bell\x07\u{200b}end",
            vec![(false, "bell"), (true, "\\x07\\u{200b}"), (false, "end")],
        ),
        (
            "cafe\u{0301} \u{0915}\u{094d}\u{0937}",
            vec![(false, "cafe\u{0301} \u{0915}\u{094d}\u{0937}")],
        ),
    ];
    for (input, expected) in cases {
        let expected: Vec<(bool, String)> = expected
            .into_iter()
            .map(|(escaped, text)| (escaped, text.to_owned()))
            .collect();
        assert_eq!(
            text_of(&escape_line(input.as_bytes()).segments),
            expected,
            "{input:?}"
        );
    }
}

#[test]
fn redaction_markers_in_flagged_chunks_become_their_own_segments() {
    let data = |seq: u64, offset: u64, text: &str, redacted: bool| Chunk::Data {
        stream: Stream::Stdout,
        seq,
        offset,
        length: text.len() as u64,
        encoding: Encoding::Utf8,
        data: text.to_owned(),
        redacted,
    };
    let text = |text: &str| Segment::Text {
        text: text.to_owned(),
    };
    let marker = || Segment::Redacted {
        text: REDACTION_MARKER.to_owned(),
    };
    let chunks = vec![
        // The command's own text, identical to a marker, in a chunk redaction did not touch.
        data(1, 0, "[redacted] mine\n", false),
        // A flagged chunk: two markers, one beside an escape, and a near miss.
        data(2, 16, "token=[redacted]\x1b [redacted][redacted\n", true),
        // A marker split across two flagged chunks is still one marker.
        data(3, 55, "key=[reda", true),
        data(4, 64, "cted] done\n", true),
        // Half of a marker-shaped text in a flagged chunk and half outside is the command's.
        data(5, 76, "[redac", true),
        data(6, 82, "ted]\n", false),
    ];
    let document = render_output(&chunks, Stream::Stdout);
    let [Block::Output { lines }] = document.blocks.as_slice() else {
        panic!("expected one output block: {:?}", document.blocks);
    };
    let segments: Vec<&[Segment]> = lines.iter().map(|line| line.segments.as_slice()).collect();
    assert_eq!(
        segments,
        vec![
            &[text("[redacted] mine")][..],
            &[
                text("token="),
                marker(),
                Segment::Escaped {
                    text: "\\x1b".to_owned()
                },
                text(" "),
                marker(),
                text("[redacted"),
            ][..],
            &[text("key="), marker(), text(" done")][..],
            &[text("[redacted]")][..],
        ]
    );
    assert_eq!(
        document.plain_text(),
        "[redacted] mine\ntoken=[redacted]\\x1b [redacted][redacted\nkey=[redacted] done\n[redacted]\n"
    );
}

#[test]
fn output_chunks_render_per_stream_with_gaps_and_base64() {
    let chunks = vec![
        Chunk::Data {
            stream: Stream::Stdout,
            seq: 1,
            offset: 0,
            length: 6,
            encoding: Encoding::Utf8,
            data: "one\ntwo".to_owned(),
            redacted: false,
        },
        Chunk::Data {
            stream: Stream::Stderr,
            seq: 2,
            offset: 0,
            length: 4,
            encoding: Encoding::Utf8,
            data: "err\n".to_owned(),
            redacted: false,
        },
        Chunk::Gap {
            stream: Stream::Stdout,
            seq: 3,
            offset: 6,
            length: 1000,
        },
        Chunk::Data {
            stream: Stream::Stdout,
            seq: 4,
            offset: 1006,
            length: 3,
            encoding: Encoding::Base64,
            data: "//8K".to_owned(),
            redacted: true,
        },
    ];
    let stdout = render_output(&chunks, Stream::Stdout);
    assert_eq!(stdout.blocks.len(), 3);
    let Block::Output { lines } = &stdout.blocks[0] else {
        panic!("expected output");
    };
    assert_eq!(lines.len(), 2);
    assert_eq!(text_of(&lines[0].segments), vec![(false, "one".to_owned())]);
    assert_eq!(stdout.blocks[1], Block::Gap { bytes: 1000 });
    let Block::Output { lines } = &stdout.blocks[2] else {
        panic!("expected output");
    };
    assert_eq!(
        text_of(&lines[0].segments),
        vec![(true, "\\xff\\xff".to_owned())]
    );
    let stderr = render_output(&chunks, Stream::Stderr);
    assert_eq!(stderr.plain_text(), "err\n");
    assert!(!stdout.truncated);
}

#[test]
fn a_one_mebibyte_capture_renders_in_bounded_memory_and_time() {
    let manifest = Manifest::load("results", "result-valid").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "size-at-limit")
        .unwrap();
    let bytes = manifest.input_bytes(case.input().unwrap()).unwrap();
    assert_eq!(bytes.len(), MAX_DOCUMENT_BYTES);
    let mut noisy = bytes.clone();
    for (index, byte) in noisy.iter_mut().enumerate() {
        if index % 4096 == 0 {
            *byte = 0x1b;
        }
    }
    let started = Instant::now();
    let document = render_bytes(&noisy);
    let elapsed = started.elapsed();
    assert!(!document.truncated);
    assert_eq!(document.rendered_bytes, MAX_DOCUMENT_BYTES);
    assert!(elapsed.as_secs() < 30, "rendering took {elapsed:?}");
    let nodes: usize = document.blocks.iter().map(node_count).sum();
    assert!(nodes <= MAX_DOCUMENT_BYTES + document.blocks.len());
    let escaped = document
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Output { lines } => Some(lines),
            _ => None,
        })
        .flatten()
        .flat_map(|line| line.segments.iter())
        .filter(|segment| matches!(segment, Segment::Escaped { .. }))
        .count();
    assert_eq!(escaped, MAX_DOCUMENT_BYTES / 4096);

    let chunk = Chunk::Data {
        stream: Stream::Stdout,
        seq: 1,
        offset: 0,
        length: (MAX_DOCUMENT_BYTES + 1) as u64,
        encoding: Encoding::Utf8,
        data: "a".repeat(MAX_DOCUMENT_BYTES + 1),
        redacted: false,
    };
    let document = render_output(&[chunk], Stream::Stdout);
    assert!(document.truncated);
    assert_eq!(document.rendered_bytes, MAX_DOCUMENT_BYTES);
}

/// Both streams together: a line takes the place of the chunk its first byte came from, so a
/// line of one stream that spans chunks stays whole and before a later line of the other, each
/// stream keeps its own order, chunks given out of order are put in order, and the two streams
/// share one bound.
#[test]
fn both_streams_render_together_in_the_order_their_chunks_were_captured() {
    let data = |stream, seq, text: &str| Chunk::Data {
        stream,
        seq,
        offset: 0,
        length: text.len() as u64,
        encoding: Encoding::Utf8,
        data: text.to_owned(),
        redacted: false,
    };
    let chunks = [
        data(Stream::Stderr, 4, "late error\n"),
        data(Stream::Stdout, 1, "one\ntwo starts "),
        data(Stream::Stderr, 2, "early error\n"),
        data(Stream::Stdout, 3, "and ends\n\nlast without a feed"),
    ];
    let (items, truncated) = render_interleaved(&chunks);
    assert!(!truncated);
    let read: Vec<(bool, String)> = items
        .iter()
        .map(|item| match item {
            OutputItem::Line { stderr, line } => (*stderr, line.plain_text()),
            OutputItem::Gap { stderr, bytes } => (*stderr, format!("gap {bytes}")),
        })
        .collect();
    assert_eq!(
        read,
        [
            (false, "one".to_owned()),
            (false, "two starts and ends".to_owned()),
            (true, "early error".to_owned()),
            (false, String::new()),
            (false, "last without a feed".to_owned()),
            (true, "late error".to_owned()),
        ]
    );

    let half = MAX_DOCUMENT_BYTES / 2 + 1;
    let (items, truncated) = render_interleaved(&[
        data(Stream::Stdout, 1, &"a".repeat(half)),
        data(Stream::Stderr, 2, &"b".repeat(half)),
    ]);
    assert!(truncated, "the two streams share one bound");
    let rendered: usize = items
        .iter()
        .map(|item| match item {
            OutputItem::Line { line, .. } => line.plain_text().len(),
            OutputItem::Gap { .. } => 0,
        })
        .sum();
    assert_eq!(rendered, MAX_DOCUMENT_BYTES);
}
