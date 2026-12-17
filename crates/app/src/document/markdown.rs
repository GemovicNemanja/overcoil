//! CommonMark into blocks and spans, through `pulldown-cmark` with no extensions.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::{Block, Document, Line, LinkAction, MAX_DEPTH, Segment, Span, bounded};

/// Renders Markdown. Input beyond the bound is dropped and reported in `truncated`.
pub fn render_markdown(input: &[u8]) -> Document {
    let (input, truncated) = bounded(input);
    let text = String::from_utf8_lossy(input);
    let mut builder = Builder::default();
    for event in Parser::new_ext(&text, Options::empty()) {
        builder.event(event);
    }
    builder.close_all();
    Document {
        blocks: builder.finish(),
        rendered_bytes: input.len(),
        truncated,
    }
}

/// What an open container collects until it closes.
enum Frame {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    List {
        ordered: bool,
        items: Vec<Vec<Block>>,
    },
    Item(Vec<Block>),
}

#[derive(Default)]
struct Inline {
    bold: u32,
    italic: u32,
    link: Option<String>,
}

#[derive(Default)]
struct Builder {
    frames: Vec<Frame>,
    /// Spans of the paragraph or heading being built, with its kind.
    spans: Vec<Span>,
    heading: Option<u8>,
    in_paragraph: bool,
    code: Option<(Option<String>, String)>,
    inline: Inline,
    /// Containers refused for depth, whose events still count for closing.
    overflow: usize,
}

impl Builder {
    fn depth(&self) -> usize {
        self.frames.len()
    }

    fn push_block(&mut self, block: Block) {
        match self.frames.last_mut() {
            Some(Frame::Root(blocks) | Frame::Quote(blocks) | Frame::Item(blocks)) => {
                blocks.push(block);
            }
            Some(Frame::List { items, .. }) => match items.last_mut() {
                Some(item) => item.push(block),
                None => items.push(vec![block]),
            },
            None => self.frames.push(Frame::Root(vec![block])),
        }
    }

    fn flush_inline(&mut self) {
        if self.spans.is_empty() && self.heading.is_none() && !self.in_paragraph {
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        let block = match self.heading.take() {
            Some(level) => Block::Heading { level, spans },
            None => Block::Paragraph { spans },
        };
        self.in_paragraph = false;
        self.push_block(block);
    }

    fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some((_, code)) = &mut self.code {
            code.push_str(text);
            return;
        }
        let span = Span {
            text: text.to_owned(),
            bold: self.inline.bold > 0,
            italic: self.inline.italic > 0,
            code: false,
            link: self
                .inline
                .link
                .as_ref()
                .map(|url| LinkAction::OpenUrl { url: url.clone() }),
        };
        self.merge_or_push(span);
    }

    fn merge_or_push(&mut self, span: Span) {
        if let Some(last) = self.spans.last_mut()
            && last.bold == span.bold
            && last.italic == span.italic
            && last.code == span.code
            && last.link == span.link
        {
            last.text.push_str(&span.text);
            return;
        }
        self.spans.push(span);
    }

    fn open(&mut self, frame: Frame) {
        if self.depth() >= MAX_DEPTH {
            self.overflow += 1;
            return;
        }
        self.frames.push(frame);
    }

    fn close(&mut self) {
        if self.overflow > 0 {
            self.overflow -= 1;
            return;
        }
        let Some(frame) = self.frames.pop() else {
            return;
        };
        let block = match frame {
            Frame::Root(blocks) => {
                self.frames.push(Frame::Root(blocks));
                return;
            }
            Frame::Quote(blocks) => Block::Quote { blocks },
            Frame::List { ordered, items } => Block::List { ordered, items },
            Frame::Item(blocks) => {
                match self.frames.last_mut() {
                    Some(Frame::List { items, .. }) => items.push(blocks),
                    _ => {
                        for block in blocks {
                            self.push_block(block);
                        }
                    }
                }
                return;
            }
        };
        self.push_block(block);
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.push_text(&text),
            Event::Code(text) => {
                let span = Span {
                    text: text.into_string(),
                    bold: self.inline.bold > 0,
                    italic: self.inline.italic > 0,
                    code: true,
                    link: self
                        .inline
                        .link
                        .as_ref()
                        .map(|url| LinkAction::OpenUrl { url: url.clone() }),
                };
                self.merge_or_push(span);
            }
            // Markup stays text: nothing a shell receives is active.
            Event::Html(text) | Event::InlineHtml(text) => self.push_text(&text),
            Event::SoftBreak => self.push_text(" "),
            Event::HardBreak => self.push_text("\n"),
            Event::Rule => {
                self.flush_inline();
                self.push_block(Block::Rule);
            }
            Event::FootnoteReference(_)
            | Event::TaskListMarker(_)
            | Event::InlineMath(_)
            | Event::DisplayMath(_) => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                self.flush_inline();
                self.in_paragraph = true;
            }
            Tag::Heading { level, .. } => {
                self.flush_inline();
                self.heading = Some(heading_level(level));
            }
            Tag::BlockQuote(_) => {
                self.flush_inline();
                self.open(Frame::Quote(Vec::new()));
            }
            Tag::CodeBlock(kind) => {
                self.flush_inline();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let info = info.trim();
                        let language = info.split_whitespace().next().unwrap_or_default();
                        (!language.is_empty()).then(|| language.to_owned())
                    }
                    CodeBlockKind::Indented => None,
                };
                self.code = Some((language, String::new()));
            }
            Tag::List(first) => {
                self.flush_inline();
                self.open(Frame::List {
                    ordered: first.is_some(),
                    items: Vec::new(),
                });
            }
            Tag::Item => {
                self.flush_inline();
                self.open(Frame::Item(Vec::new()));
            }
            Tag::Emphasis => self.inline.italic += 1,
            Tag::Strong => self.inline.bold += 1,
            Tag::Link { dest_url, .. } => {
                self.inline.link = link_action(&dest_url);
            }
            Tag::Image {
                title, dest_url, ..
            } => {
                // No image is fetched. Its description is text; the destination is dropped.
                let label = if title.is_empty() {
                    dest_url.into_string()
                } else {
                    title.into_string()
                };
                self.push_text(&format!("[image: {label}]"));
            }
            Tag::Strikethrough
            | Tag::Superscript
            | Tag::Subscript
            | Tag::HtmlBlock
            | Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::Table(_)
            | Tag::TableHead
            | Tag::TableRow
            | Tag::TableCell
            | Tag::MetadataBlock(_) => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) => self.flush_inline(),
            TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item => {
                self.flush_inline();
                self.close();
            }
            TagEnd::CodeBlock => {
                if let Some((language, code)) = self.code.take() {
                    let lines = code
                        .strip_suffix('\n')
                        .unwrap_or(&code)
                        .split('\n')
                        .map(|line| Line {
                            segments: vec![Segment::Text {
                                text: line.to_owned(),
                            }],
                        })
                        .collect();
                    self.push_block(Block::Code { language, lines });
                }
            }
            TagEnd::Emphasis => self.inline.italic = self.inline.italic.saturating_sub(1),
            TagEnd::Strong => self.inline.bold = self.inline.bold.saturating_sub(1),
            TagEnd::Link => self.inline.link = None,
            TagEnd::Image
            | TagEnd::Strikethrough
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::HtmlBlock
            | TagEnd::FootnoteDefinition
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::Table
            | TagEnd::TableHead
            | TagEnd::TableRow
            | TagEnd::TableCell
            | TagEnd::MetadataBlock(_) => {}
        }
    }

    fn close_all(&mut self) {
        self.flush_inline();
        if let Some((language, code)) = self.code.take() {
            let lines = code
                .split('\n')
                .map(|line| Line {
                    segments: vec![Segment::Text {
                        text: line.to_owned(),
                    }],
                })
                .collect();
            self.push_block(Block::Code { language, lines });
        }
        self.overflow = 0;
        while self.frames.len() > 1 {
            self.close();
        }
    }

    fn finish(self) -> Vec<Block> {
        self.frames
            .into_iter()
            .flat_map(|frame| match frame {
                Frame::Root(blocks) | Frame::Quote(blocks) | Frame::Item(blocks) => blocks,
                Frame::List { items, .. } => items.into_iter().flatten().collect(),
            })
            .collect()
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// The action a link destination becomes, or none for a scheme a shell must not open.
pub fn link_action(destination: &str) -> Option<String> {
    let lower = destination.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
    {
        Some(destination.to_owned())
    } else {
        None
    }
}
