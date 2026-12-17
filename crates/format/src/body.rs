//! The Markdown body, its Run section and its Run block: `spec/format/parsing.md`.
//!
//! The block structure comes from `pulldown-cmark`, a CommonMark parser, so what counts as a
//! heading, a container or a code block is CommonMark's decision, not a private approximation
//! of it. Every span and every fence detail is then read from the original bytes: the contract
//! measures spans before normalization and states fence rules CommonMark leaves looser.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::diagnostic::{Diagnostic, DiagnosticCode, Severity};
use crate::frontmatter::Runner;
use crate::lines::{is_blank, line_bounds, next_line_start};
use crate::yaml::span;

/// Block quotes and list items may nest this deep.
pub(crate) const MAX_CONTAINER_DEPTH: usize = 32;

/// What a Run block's info string names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Block {
    /// An `argv` or `bash` block, which runs a process.
    Process(Runner),
    /// A `flow` block, which only a version 2 file may hold.
    Flow,
}

/// The Run block as found in the body, before its runner's checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunBlock {
    pub block: Block,
    /// The content lines, each terminated by LF.
    pub source: String,
    /// The first content byte.
    pub content_start: usize,
    /// The start of the closing fence line.
    pub content_end: usize,
}

#[derive(Debug, Default)]
pub(crate) struct Body {
    pub run: Option<RunBlock>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Scans the body, which starts at `body_start`, for its Run section and Run block. A `flow`
/// info string is accepted only when `flows` is true, in a version 2 file.
pub(crate) fn scan(file: &[u8], body_start: usize, flows: bool) -> Body {
    let Ok(text) = std::str::from_utf8(file.get(body_start..).unwrap_or(&[])) else {
        return Body::default();
    };
    let mut scanner = Scanner {
        file,
        flows,
        body: Body::default(),
        containers: 0,
        nesting: 0,
        run_heading: None,
        in_section: false,
        block_found: false,
        skip_before: 0,
    };
    let parser = Parser::new_ext(text, Options::empty()).into_offset_iter();
    for (event, range) in parser {
        let at = body_start + range.start;
        if at < scanner.skip_before {
            continue;
        }
        let stop = match event {
            Event::Start(tag) => scanner.start(tag, at, body_start + range.end),
            Event::End(TagEnd::BlockQuote(_) | TagEnd::Item) => {
                scanner.containers = scanner.containers.saturating_sub(1);
                scanner.nesting = scanner.nesting.saturating_sub(1);
                false
            }
            Event::End(TagEnd::List(_)) => {
                scanner.containers = scanner.containers.saturating_sub(1);
                false
            }
            Event::Rule => {
                scanner.section_content(at);
                false
            }
            _ => false,
        };
        if stop {
            return scanner.body;
        }
    }
    scanner.finish(file.len());
    scanner.body
}

struct Scanner<'a> {
    file: &'a [u8],
    /// Whether a `flow` block is a Run block, as it is in a version 2 file.
    flows: bool,
    body: Body,
    /// Open block quotes, lists and list items: a block inside one is documentation.
    containers: usize,
    /// Open block quotes and list items, against the nesting limit.
    nesting: usize,
    /// The Run heading's line content.
    run_heading: Option<(usize, usize)>,
    in_section: bool,
    block_found: bool,
    /// Events before this offset lie inside the Run block as the contract bounds it.
    skip_before: usize,
}

impl Scanner<'_> {
    fn report(&mut self, code: DiagnosticCode, start: usize, end: usize, message: &str) {
        let severity = if code == DiagnosticCode::RunHeadingIgnored {
            Severity::Warning
        } else {
            Severity::Error
        };
        self.body.diagnostics.push(Diagnostic {
            code,
            severity,
            span: span(start, end),
            field: None,
            message: Some(message.to_owned()),
        });
    }

    /// Handles a block start. Returns whether the body's checks stop here.
    fn start(&mut self, tag: Tag<'_>, at: usize, end: usize) -> bool {
        match tag {
            Tag::BlockQuote(_) | Tag::Item => {
                self.section_content(at);
                self.containers += 1;
                self.nesting += 1;
                if self.nesting > MAX_CONTAINER_DEPTH {
                    self.report(
                        DiagnosticCode::LimitExceeded,
                        at,
                        at + 1,
                        "Block quotes and list items nest deeper than the format allows.",
                    );
                    return true;
                }
                false
            }
            Tag::List(_) => {
                self.section_content(at);
                self.containers += 1;
                false
            }
            Tag::Heading { level, .. } => {
                self.heading(level, at, end);
                false
            }
            Tag::CodeBlock(kind) => self.code_block(&kind, at),
            Tag::Paragraph
            | Tag::HtmlBlock
            | Tag::Table(_)
            | Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::MetadataBlock(_) => {
                self.section_content(at);
                false
            }
            _ => false,
        }
    }

    /// A block other than the Run block inside the Run section.
    fn section_content(&mut self, at: usize) {
        if self.containers == 0 && self.in_section {
            let (start, end) = line_bounds(self.file, at);
            self.report(
                DiagnosticCode::RunSectionContent,
                start,
                end,
                "The Run section holds only blank lines and its one fenced code block; move documentation outside it.",
            );
        }
    }

    fn heading(&mut self, level: HeadingLevel, at: usize, end: usize) {
        let (line_start, line_end) = line_bounds(self.file, at);
        let content = self.file.get(line_start..line_end).unwrap_or(&[]);
        let text = if self.file.get(at) == Some(&b'#') {
            atx_text(self.file.get(at..line_end).unwrap_or(&[]))
        } else {
            setext_text(self.file, at, end)
        };
        let top = self.containers == 0;
        let is_run = top && at == line_start && is_run_heading(content);
        let looks_like_run = level == HeadingLevel::H2 && text == b"Run";
        if top && matches!(level, HeadingLevel::H1 | HeadingLevel::H2) {
            self.in_section = false;
            if is_run {
                if self.run_heading.is_some() {
                    self.report(
                        DiagnosticCode::RunSectionDuplicate,
                        line_start,
                        line_end,
                        "A command file has exactly one Run section; remove this one.",
                    );
                } else {
                    self.run_heading = Some((line_start, line_end));
                    self.in_section = true;
                }
            } else if looks_like_run {
                self.report(
                    DiagnosticCode::RunHeadingIgnored,
                    line_start,
                    line_end,
                    "This heading reads Run but isn\u{2019}t the Run heading, which is exactly `## Run` at the start of a line.",
                );
            }
        } else {
            if looks_like_run {
                self.report(
                    DiagnosticCode::RunHeadingIgnored,
                    line_start,
                    line_end,
                    "This heading reads Run but isn\u{2019}t the Run heading: it sits inside a block quote or list.",
                );
            }
            if top {
                self.section_content(at);
            }
        }
    }

    /// Handles a code block. Returns whether the body's checks stop here.
    fn code_block(&mut self, kind: &CodeBlockKind<'_>, at: usize) -> bool {
        if self.containers > 0 || !self.in_section {
            return false;
        }
        if self.block_found || matches!(kind, CodeBlockKind::Indented) {
            self.section_content(at);
            return false;
        }
        self.block_found = true;
        let (line_start, line_end) = line_bounds(self.file, at);
        if at != line_start {
            self.report(
                DiagnosticCode::RunFenceInvalid,
                line_start,
                line_end,
                "The Run block\u{2019}s opening fence must start at the beginning of its line.",
            );
            return false;
        }
        let fence_line = self.file.get(line_start..line_end).unwrap_or(&[]);
        let fence_char = fence_line.first().copied().unwrap_or(b'`');
        let fence_len = fence_line.iter().take_while(|&&b| b == fence_char).count();
        let info = fence_line.get(fence_len..).unwrap_or(&[]);

        let mut content: Vec<(usize, usize)> = Vec::new();
        let mut pos = next_line_start(self.file, line_start);
        let mut closing = None;
        while pos < self.file.len() {
            let (start, end) = line_bounds(self.file, pos);
            let line = self.file.get(start..end).unwrap_or(&[]);
            if is_closing_fence(line, fence_char, fence_len) {
                closing = Some(start);
                break;
            }
            content.push((start, end));
            pos = next_line_start(self.file, pos);
        }
        let Some(closing) = closing else {
            self.report(
                DiagnosticCode::RunFenceInvalid,
                line_start,
                line_end,
                "The Run block has no closing fence, so it runs to the end of the file.",
            );
            return true;
        };
        self.skip_before = next_line_start(self.file, closing);
        let all_blank = content
            .iter()
            .all(|&(start, end)| is_blank(self.file.get(start..end).unwrap_or(&[])));
        if all_blank {
            self.report(
                DiagnosticCode::RunBlockMissing,
                line_start,
                line_end,
                "The Run block has no content lines.",
            );
            return false;
        }
        let block = match info {
            b"argv" => Block::Process(Runner::Argv),
            b"bash" => Block::Process(Runner::Bash),
            b"flow" if self.flows => Block::Flow,
            _ => {
                self.report(
                    DiagnosticCode::RunRunnerUnsupported,
                    line_start,
                    line_end,
                    if self.flows {
                        "The Run block\u{2019}s info string must be exactly argv, bash or flow."
                    } else {
                        "The Run block\u{2019}s info string must be exactly argv or bash; a flow block needs format version 2."
                    },
                );
                return false;
            }
        };
        let mut source = String::new();
        for &(start, end) in &content {
            if let Ok(line) = std::str::from_utf8(self.file.get(start..end).unwrap_or(&[])) {
                source.push_str(line);
            }
            source.push('\n');
        }
        self.body.run = Some(RunBlock {
            block,
            source,
            content_start: content.first().map_or(closing, |&(start, _)| start),
            content_end: closing,
        });
        false
    }

    fn finish(&mut self, file_len: usize) {
        match self.run_heading {
            None => self.report(
                DiagnosticCode::RunBlockMissing,
                file_len,
                file_len,
                "The body has no Run section; add `## Run` followed by one fenced argv or bash block.",
            ),
            Some((start, end)) if !self.block_found => self.report(
                DiagnosticCode::RunBlockMissing,
                start,
                end,
                "The Run section holds no fenced code block.",
            ),
            Some(_) => {}
        }
    }
}

/// Whether a line's content is exactly `## Run`, optionally followed by spaces or tabs.
fn is_run_heading(content: &[u8]) -> bool {
    content
        .strip_prefix(b"## Run")
        .is_some_and(|rest| rest.iter().all(|&b| b == b' ' || b == b'\t'))
}

/// The text of an ATX heading from its first `#`: the `#` run, whitespace and any closing
/// sequence removed.
fn atx_text(line: &[u8]) -> &[u8] {
    let hashes = line.iter().take_while(|&&b| b == b'#').count();
    let rest = trim(line.get(hashes..).unwrap_or(&[]));
    let closing = rest.iter().rev().take_while(|&&b| b == b'#').count();
    if closing == 0 {
        return rest;
    }
    let before = rest.len() - closing;
    match rest.get(..before) {
        Some([]) => &[],
        Some(head) if head.last().is_some_and(|&b| b == b' ' || b == b'\t') => trim(head),
        _ => rest,
    }
}

/// The text of a setext heading whose event range runs from `at` to `end`: everything before
/// its underline line.
fn setext_text(file: &[u8], at: usize, end: usize) -> &[u8] {
    let underline = end.saturating_sub(1).max(at);
    let (underline_start, _) = line_bounds(file, underline);
    let text_end = underline_start.max(at);
    trim(file.get(at..text_end).unwrap_or(&[]))
}

fn trim(bytes: &[u8]) -> &[u8] {
    let is_space = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r');
    let start = bytes
        .iter()
        .position(|b| !is_space(b))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_space(b))
        .map_or(start, |i| i + 1);
    bytes.get(start..end).unwrap_or(&[])
}

/// A closing fence: the same character, at least as long as the opening fence, with nothing but
/// spaces or tabs after it and no indentation.
pub(crate) fn is_closing_fence(line: &[u8], fence_char: u8, fence_len: usize) -> bool {
    let run = line.iter().take_while(|&&b| b == fence_char).count();
    run >= fence_len && is_blank(line.get(run..).unwrap_or(&[]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_text(body: &str) -> Body {
        scan(body.as_bytes(), 0, false)
    }

    fn codes(body: &Body) -> Vec<(DiagnosticCode, u64, u64)> {
        body.diagnostics
            .iter()
            .map(|d| (d.code, d.span.start, d.span.end))
            .collect()
    }

    #[test]
    fn finds_the_run_block_and_normalizes_its_source() {
        let body =
            scan_text("# T\n\n## Run\n\n```bash\nset -e\r\n\n\techo\n```\n\n## Notes\n\nText.\n");
        assert!(body.diagnostics.is_empty(), "{:?}", body.diagnostics);
        let run = body.run.unwrap();
        assert_eq!(run.block, Block::Process(Runner::Bash));
        assert_eq!(run.source, "set -e\n\n\techo\n");
        assert_eq!((run.content_start, run.content_end), (21, 36));
    }

    #[test]
    fn heading_text_ignores_closing_sequences_and_keeps_inline_markup() {
        assert_eq!(atx_text(b"## Run ##"), b"Run");
        assert_eq!(atx_text(b"## Run #"), b"Run");
        assert_eq!(atx_text(b"## Run# "), b"Run#");
        assert_eq!(atx_text(b"## Run\t"), b"Run");
        assert_eq!(atx_text(b"##"), b"");
        assert_eq!(atx_text(b"## *Run*"), b"*Run*");
        assert_eq!(atx_text(b"## Run\\"), b"Run\\");
        let body = scan_text("## *Run*\n\nRun  \n---\n\n## Run\n\n```argv\n[]\n```\n");
        assert_eq!(
            codes(&body),
            vec![(DiagnosticCode::RunHeadingIgnored, 10, 15)]
        );
    }

    #[test]
    fn a_heading_inside_an_html_block_is_html() {
        let body = scan_text("<div>\n## Run\n</div>\n");
        assert_eq!(
            codes(&body),
            vec![(DiagnosticCode::RunBlockMissing, 20, 20)]
        );
    }

    #[test]
    fn a_closing_fence_needs_no_indentation() {
        let body = scan_text("## Run\n\n```argv\n[\"x\"]\n ```\nafter\n```\n");
        assert!(body.diagnostics.is_empty(), "{:?}", body.diagnostics);
        assert_eq!(body.run.unwrap().source, "[\"x\"]\n ```\nafter\n");
        let body = scan_text("## Run\n\n```argv\n[\"x\"]\n ```\nafter\n");
        assert_eq!(codes(&body), vec![(DiagnosticCode::RunFenceInvalid, 8, 15)]);
    }

    #[test]
    fn a_later_section_ends_the_run_section() {
        let body =
            scan_text("## Run\n\n```argv\n[\"x\"]\n```\n\n### Sub\n\ntext\n\n## Next\n\nmore\n");
        assert_eq!(
            codes(&body),
            vec![
                (DiagnosticCode::RunSectionContent, 27, 34),
                (DiagnosticCode::RunSectionContent, 36, 40),
            ]
        );
        assert!(body.run.is_some());
    }

    #[test]
    fn container_depth_counts_quotes_and_items_not_lists() {
        let mut deep = String::new();
        for _ in 0..MAX_CONTAINER_DEPTH {
            deep.push_str("- ");
        }
        deep.push_str("x\n\n## Run\n\n```argv\n[\"x\"]\n```\n");
        assert!(scan_text(&deep).diagnostics.is_empty());
        let mut deeper = String::new();
        for _ in 0..=MAX_CONTAINER_DEPTH {
            deeper.push_str("- ");
        }
        deeper.push_str("x\n");
        let body = scan_text(&deeper);
        assert_eq!(codes(&body), vec![(DiagnosticCode::LimitExceeded, 64, 65)]);
    }
}
