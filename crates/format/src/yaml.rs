//! The YAML subset a command file's frontmatter is written in: `spec/format/parsing.md`.
//!
//! The parser is hand-written rather than a general YAML library because every node needs a byte
//! span into the original file, and because the subset forbids what such a library accepts
//! silently: `yes` as a boolean, `0755` as an octal number, duplicate keys, anchors, aliases,
//! merge keys and tags. Each of those is a diagnostic here, spanning the bytes that caused it.
//!
//! The parser reads bytes the encoding stage has already accepted: well-formed UTF-8 with no NUL
//! and no bare CR, so a CR is always followed by LF and every indicator it looks for is ASCII.

use std::collections::HashSet;

use crate::diagnostic::{ByteSpan, DiagnosticCode};

/// The deepest nesting a version 1 frontmatter accepts. Each mapping and sequence is one level,
/// and the top-level collection is level 1.
pub(crate) const MAX_DEPTH: usize = 8;

/// The deepest nesting a version 2 frontmatter accepts.
pub(crate) const MAX_DEPTH_2: usize = 12;

/// The deepest nesting a flow block accepts.
pub(crate) const MAX_FLOW_DEPTH: usize = 16;

/// The integers the subset resolves: JSON's safe integers, so every value survives a double.
pub(crate) const MAX_INTEGER: i64 = 9_007_199_254_740_991;

/// A resolved YAML node with the span of the bytes that wrote it.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub value: Value,
    pub span: ByteSpan,
}

/// The JSON-compatible values the subset resolves.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Integer(i64),
    Number(f64),
    String(String),
    Sequence(Vec<Node>),
    Mapping(Vec<Entry>),
}

/// One mapping entry; keys are always strings.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub key: String,
    pub key_span: ByteSpan,
    pub value: Node,
}

/// The first problem in document order, which stops parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Error {
    pub code: DiagnosticCode,
    pub span: ByteSpan,
}

/// Parses `file[start..end]`, a frontmatter text or a flow block's content lines, with
/// collections nested at most `max_depth` levels. Spans are offsets into `file`.
pub(crate) fn parse_nested(
    file: &[u8],
    start: usize,
    end: usize,
    max_depth: usize,
) -> Result<Node, Error> {
    let mut parser = Parser::new(file, start, end, max_depth);
    parser.parse_document()
}

/// Parses a frontmatter text as [`parse_nested`] does, except in the value of a top-level member
/// `defined` doesn't list: there a plain scalar the subset would reject as ambiguous or as a
/// number out of range is read as a string (`spec/format/parsing.md`, properties the format
/// doesn't define), since nothing reads that value.
pub(crate) fn parse_frontmatter(
    file: &[u8],
    start: usize,
    end: usize,
    max_depth: usize,
    defined: &'static [&'static str],
) -> Result<Node, Error> {
    let mut parser = Parser::new(file, start, end, max_depth);
    parser.defined = Some(defined);
    parser.parse_document()
}

pub(crate) fn span(start: usize, end: usize) -> ByteSpan {
    ByteSpan {
        start: start as u64,
        end: end as u64,
    }
}

impl Node {
    /// The resolved value as JSON. A number the subset resolves as a non-integer becomes a JSON
    /// number when it is finite, which every resolved number is.
    pub(crate) fn to_json(&self) -> serde_json::Value {
        use serde_json::{Map, Number, Value as Json};
        match &self.value {
            Value::Null => Json::Null,
            Value::Bool(value) => Json::Bool(*value),
            Value::Integer(value) => Json::Number(Number::from(*value)),
            Value::Number(value) => Number::from_f64(*value).map_or(Json::Null, Json::Number),
            Value::String(text) => Json::String(text.clone()),
            Value::Sequence(items) => Json::Array(items.iter().map(Self::to_json).collect()),
            Value::Mapping(entries) => {
                let mut map = Map::new();
                for entry in entries {
                    map.insert(entry.key.clone(), entry.value.to_json());
                }
                Json::Object(map)
            }
        }
    }

    pub(crate) fn start(&self) -> usize {
        self.span.start as usize
    }

    pub(crate) fn end(&self) -> usize {
        self.span.end as usize
    }
}

/// One line of the frontmatter text: its content bounds, which exclude the terminator, and its
/// indentation in spaces.
#[derive(Debug, Clone, Copy)]
struct Line {
    start: usize,
    end: usize,
    indent: usize,
}

enum Stop {
    /// The line ended, or a comment began.
    LineEnd,
    /// A `#` comment began; the scalar can't continue on later lines.
    Comment,
    /// A `:` mapping indicator at this offset.
    Colon(usize),
    /// A flow indicator at this offset: `,`, `]` or `}` end the scalar; `[` and `{` are invalid.
    Flow(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Chomp {
    Strip,
    Clip,
    Keep,
}

struct Key {
    text: String,
    span: ByteSpan,
}

struct Parser<'a> {
    file: &'a [u8],
    text_start: usize,
    text_end: usize,
    lines: Vec<Line>,
    pos: usize,
    depth: usize,
    max_depth: usize,
    /// The top-level members a frontmatter defines, when the text is one; see
    /// [`parse_frontmatter`].
    defined: Option<&'static [&'static str]>,
    /// Whether the parser is inside the value of a top-level member `defined` doesn't list.
    lenient: bool,
}

impl<'a> Parser<'a> {
    fn new(file: &'a [u8], start: usize, end: usize, max_depth: usize) -> Self {
        let mut lines = Vec::new();
        let mut line_start = start;
        while line_start < end {
            let content = file.get(line_start..end).unwrap_or(&[]);
            let (len, terminated) = match content.iter().position(|&b| b == b'\n') {
                Some(lf) => (lf, 1),
                None => (content.len(), 0),
            };
            let mut content_end = line_start + len;
            if content_end > line_start && file.get(content_end - 1) == Some(&b'\r') {
                content_end -= 1;
            }
            let indent = content.iter().take(len).take_while(|&&b| b == b' ').count();
            lines.push(Line {
                start: line_start,
                end: content_end,
                indent,
            });
            line_start += len + terminated;
        }
        Self {
            file,
            text_start: start,
            text_end: end,
            lines,
            pos: start,
            depth: 0,
            max_depth,
            defined: None,
            lenient: false,
        }
    }

    // ----- errors -------------------------------------------------------------------------------

    fn error(&self, code: DiagnosticCode, start: usize, end: usize) -> Error {
        Error {
            code,
            span: span(start, end),
        }
    }

    /// Text that isn't valid YAML spans the whole text: the frontmatter text, or a flow block's
    /// content lines.
    fn syntax(&self) -> Error {
        self.error(DiagnosticCode::YamlSyntax, self.text_start, self.text_end)
    }

    fn unsupported(&self, start: usize, end: usize) -> Error {
        self.error(DiagnosticCode::YamlUnsupported, start, end)
    }

    // ----- bytes and lines ----------------------------------------------------------------------

    fn byte(&self, pos: usize) -> Option<u8> {
        if pos < self.text_end {
            self.file.get(pos).copied()
        } else {
            None
        }
    }

    fn bytes(&self, start: usize, end: usize) -> &'a [u8] {
        self.file.get(start..end).unwrap_or(&[])
    }

    fn text(&self, start: usize, end: usize) -> Result<&'a str, Error> {
        std::str::from_utf8(self.bytes(start, end)).map_err(|_| self.syntax())
    }

    /// The index of the line containing `pos`, or the line count when `pos` is the end of the
    /// text. A line start is contained by its own line.
    fn containing(&self, pos: usize) -> usize {
        if pos >= self.text_end {
            return self.lines.len();
        }
        self.lines
            .partition_point(|line| line.start <= pos)
            .saturating_sub(1)
    }

    fn line(&self, index: usize) -> Option<Line> {
        self.lines.get(index).copied()
    }

    /// The content end of the line containing `pos`.
    fn line_end(&self, pos: usize) -> usize {
        match self.line(self.containing(pos)) {
            Some(line) => line.end,
            None => self.text_end,
        }
    }

    fn line_start(&self, pos: usize) -> usize {
        match self.line(self.containing(pos)) {
            Some(line) => line.start,
            None => self.text_end,
        }
    }

    /// The start of the line after the one containing `pos`, or the end of the text.
    fn next_line_start(&self, pos: usize) -> usize {
        match self.line(self.containing(pos) + 1) {
            Some(line) => line.start,
            None => self.text_end,
        }
    }

    fn is_blank(&self, line: Line) -> bool {
        self.bytes(line.start, line.end)
            .iter()
            .all(|&b| b == b' ' || b == b'\t')
    }

    fn is_comment(&self, line: Line) -> bool {
        self.bytes(line.start, line.end)
            .iter()
            .find(|&&b| b != b' ' && b != b'\t')
            == Some(&b'#')
    }

    /// Rejects a directive or a document marker, which the subset never accepts, wherever the
    /// parser meets the line.
    fn visit(&self, line: Line) -> Result<(), Error> {
        let content = self.bytes(line.start, line.end);
        if content.first() == Some(&b'%') {
            return Err(self.unsupported(line.start, line.end));
        }
        if (content.starts_with(b"---") || content.starts_with(b"..."))
            && matches!(content.get(3), None | Some(&b' ') | Some(&b'\t'))
        {
            return Err(self.unsupported(line.start, line.start + 3));
        }
        Ok(())
    }

    /// The next line from `index` that holds content, skipping blank and comment lines.
    fn next_content_line(&self, index: usize) -> Result<Option<usize>, Error> {
        let mut index = index;
        while let Some(line) = self.line(index) {
            self.visit(line)?;
            if self.is_blank(line) || self.is_comment(line) {
                index += 1;
                continue;
            }
            // Tabs never count as indentation, so a block node can't start after one.
            if self.byte(line.start + line.indent) == Some(b'\t') {
                return Err(self.syntax());
            }
            return Ok(Some(index));
        }
        Ok(None)
    }

    fn is_space(b: Option<u8>) -> bool {
        matches!(b, Some(b' ') | Some(b'\t'))
    }

    /// Whether the indicator at `pos` is followed by a space, a tab or the line's end.
    fn indicator_at(&self, pos: usize) -> bool {
        let next = pos + 1;
        next >= self.line_end(pos) || Self::is_space(self.byte(next))
    }

    fn skip_spaces(&mut self) {
        while Self::is_space(self.byte(self.pos)) {
            self.pos += 1;
        }
    }

    /// After an inline node: only spaces and a comment may follow on the line. Moves to the next
    /// line.
    fn finish_line(&mut self) -> Result<(), Error> {
        self.skip_spaces();
        let end = self.line_end(self.pos);
        if self.pos < end && self.byte(self.pos) != Some(b'#') {
            return Err(self.syntax());
        }
        self.pos = self.next_line_start(self.pos);
        Ok(())
    }

    // ----- depth --------------------------------------------------------------------------------

    fn enter(&mut self, at: usize) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > self.max_depth {
            return Err(self.error(DiagnosticCode::LimitExceeded, at, at + 1));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// Before the value of the member `key` of the mapping at the current depth: reads it
    /// leniently when it is a top-level member the frontmatter doesn't define. Returns whether
    /// the parser read leniently before, which the caller restores after the value.
    fn enter_member(&mut self, key: &str) -> bool {
        let outer = self.lenient;
        if self.depth == 1
            && let Some(defined) = self.defined
        {
            self.lenient = !defined.contains(&key);
        }
        outer
    }

    // ----- document -----------------------------------------------------------------------------

    fn parse_document(&mut self) -> Result<Node, Error> {
        let Some(index) = self.next_content_line(0)? else {
            return Ok(Node {
                value: Value::Null,
                span: span(self.text_start, self.text_start),
            });
        };
        let line = self.lines[index];
        self.pos = line.start + line.indent;
        let node = self.parse_block_node(0)?;
        if self.next_content_line(self.containing(self.pos))?.is_some() {
            return Err(self.syntax());
        }
        Ok(node)
    }

    // ----- block nodes --------------------------------------------------------------------------

    /// Parses the node starting at `self.pos`, the first content byte of a line or the byte after
    /// a `- `. Lines that continue or nest inside it must be indented at least `min_indent`.
    /// Returns with `self.pos` at the start of the first line it didn't consume.
    fn parse_block_node(&mut self, min_indent: usize) -> Result<Node, Error> {
        let start = self.pos;
        let column = start - self.line_start(start);
        match self.byte(start) {
            Some(b'&') | Some(b'*') | Some(b'!') => Err(self.unsupported_token(start)),
            Some(b'|') | Some(b'>') => self.parse_block_scalar(min_indent),
            Some(b'"') | Some(b'\'') => {
                let scalar = self.parse_quoted(min_indent)?;
                if let Some(colon) = self.mapping_colon(self.pos) {
                    let key = self.quoted_key(&scalar)?;
                    self.pos = colon;
                    self.parse_block_mapping(key, column)
                } else {
                    self.finish_line()?;
                    Ok(scalar)
                }
            }
            Some(b'[') | Some(b'{') => {
                let node = self.parse_flow_node(min_indent)?;
                if self.mapping_colon(self.pos).is_some() {
                    return Err(self.unsupported(node.start(), node.end()));
                }
                self.finish_line()?;
                Ok(node)
            }
            Some(b'-') if self.indicator_at(start) => self.parse_block_sequence(column),
            Some(b'?') if self.indicator_at(start) => Err(self.unsupported(start, start + 1)),
            Some(b':') if self.indicator_at(start) => Err(self.syntax()),
            Some(b'@') | Some(b'`') | Some(b',') | Some(b']') | Some(b'}') | Some(b'%')
            | Some(b'#') => Err(self.syntax()),
            Some(_) => {
                let (end, stop) = self.scan_plain_line(start, false);
                if let Stop::Colon(colon) = stop {
                    let key = self.plain_key(start, end)?;
                    self.pos = colon;
                    self.parse_block_mapping(key, column)
                } else {
                    self.finish_plain_scalar(start, end, stop, min_indent, false)
                }
            }
            None => Err(self.syntax()),
        }
    }

    /// An anchor, alias or tag: the token from its indicator to the next space or flow indicator.
    fn unsupported_token(&self, start: usize) -> Error {
        let end = self.line_end(start);
        let mut pos = start + 1;
        while pos < end
            && !matches!(
                self.byte(pos),
                Some(b' ')
                    | Some(b'\t')
                    | Some(b',')
                    | Some(b'[')
                    | Some(b']')
                    | Some(b'{')
                    | Some(b'}')
            )
        {
            pos += 1;
        }
        self.unsupported(start, pos)
    }

    /// The offset of a `:` mapping indicator after optional spaces at `pos`, when there is one.
    fn mapping_colon(&self, pos: usize) -> Option<usize> {
        let mut pos = pos;
        while Self::is_space(self.byte(pos)) {
            pos += 1;
        }
        if self.byte(pos) == Some(b':') && pos < self.line_end(pos) && self.indicator_at(pos) {
            Some(pos)
        } else {
            None
        }
    }

    fn parse_block_mapping(&mut self, first_key: Key, indent: usize) -> Result<Node, Error> {
        let start = first_key.span.start as usize;
        self.enter(start)?;
        let mut entries: Vec<Entry> = Vec::new();
        let mut seen = HashSet::new();
        let mut key = first_key;
        loop {
            if !seen.insert(key.text.clone()) {
                return Err(self.error(
                    DiagnosticCode::YamlDuplicateKey,
                    key.span.start as usize,
                    key.span.end as usize,
                ));
            }
            // self.pos is at the colon.
            self.pos += 1;
            let outer = self.enter_member(&key.text);
            let value = self.parse_mapping_value(indent);
            self.lenient = outer;
            let value = value?;
            entries.push(Entry {
                key: key.text,
                key_span: key.span,
                value,
            });
            let Some(index) = self.next_content_line(self.containing(self.pos))? else {
                self.pos = self.text_end;
                break;
            };
            let line = self.lines[index];
            if line.indent < indent {
                self.pos = line.start;
                break;
            }
            if line.indent > indent {
                return Err(self.syntax());
            }
            self.pos = line.start + indent;
            key = self.parse_key()?;
        }
        self.leave();
        let end = entries.last().map_or(start, |entry| entry.value.end());
        Ok(Node {
            value: Value::Mapping(entries),
            span: span(start, end),
        })
    }

    /// A mapping key at `self.pos`, leaving `self.pos` at its colon.
    fn parse_key(&mut self) -> Result<Key, Error> {
        let start = self.pos;
        match self.byte(start) {
            Some(b'&') | Some(b'*') | Some(b'!') => Err(self.unsupported_token(start)),
            Some(b'?') if self.indicator_at(start) => Err(self.unsupported(start, start + 1)),
            Some(b'"') | Some(b'\'') => {
                let scalar = self.parse_quoted(usize::MAX)?;
                let Some(colon) = self.mapping_colon(self.pos) else {
                    return Err(self.syntax());
                };
                self.pos = colon;
                self.quoted_key(&scalar)
            }
            Some(b'[') | Some(b'{') => {
                let node = self.parse_flow_node(usize::MAX)?;
                if self.mapping_colon(self.pos).is_some() {
                    Err(self.unsupported(node.start(), node.end()))
                } else {
                    Err(self.syntax())
                }
            }
            Some(b'-') | Some(b':') if self.indicator_at(start) => Err(self.syntax()),
            Some(b'|') | Some(b'>') | Some(b'@') | Some(b'`') | Some(b',') | Some(b']')
            | Some(b'}') | Some(b'%') | Some(b'#') => Err(self.syntax()),
            Some(_) => {
                let (end, stop) = self.scan_plain_line(start, false);
                let Stop::Colon(colon) = stop else {
                    return Err(self.syntax());
                };
                let key = self.plain_key(start, end)?;
                self.pos = colon;
                Ok(key)
            }
            None => Err(self.syntax()),
        }
    }

    fn plain_key(&self, start: usize, end: usize) -> Result<Key, Error> {
        let text = self.text(start, end)?;
        if text == "<<" {
            return Err(self.unsupported(start, end));
        }
        match resolve_plain(text) {
            Resolution::Value(Value::String(text)) => Ok(Key {
                text,
                span: span(start, end),
            }),
            Resolution::Ambiguous | Resolution::OutOfRange if self.lenient => Ok(Key {
                text: text.to_owned(),
                span: span(start, end),
            }),
            _ => Err(self.error(DiagnosticCode::YamlAmbiguousScalar, start, end)),
        }
    }

    fn quoted_key(&self, scalar: &Node) -> Result<Key, Error> {
        let Value::String(text) = &scalar.value else {
            return Err(self.syntax());
        };
        if text == "<<" {
            return Err(self.unsupported(scalar.start(), scalar.end()));
        }
        Ok(Key {
            text: text.clone(),
            span: scalar.span,
        })
    }

    /// The value after a mapping entry's colon, at `self.pos`.
    fn parse_mapping_value(&mut self, indent: usize) -> Result<Node, Error> {
        let after_colon = self.pos;
        self.skip_spaces();
        let start = self.pos;
        let at_end = start >= self.line_end(start);
        match self.byte(start) {
            _ if at_end => self.parse_indented_value(after_colon, indent),
            Some(b'#') => self.parse_indented_value(after_colon, indent),
            Some(b'&') | Some(b'*') | Some(b'!') => Err(self.unsupported_token(start)),
            Some(b'|') | Some(b'>') => self.parse_block_scalar(indent + 1),
            Some(b'"') | Some(b'\'') => {
                let scalar = self.parse_quoted(indent + 1)?;
                self.finish_line()?;
                Ok(scalar)
            }
            Some(b'[') | Some(b'{') => {
                let node = self.parse_flow_node(indent + 1)?;
                self.finish_line()?;
                Ok(node)
            }
            Some(b'?') if self.indicator_at(start) => Err(self.unsupported(start, start + 1)),
            Some(b'-') | Some(b':') if self.indicator_at(start) => Err(self.syntax()),
            Some(b'@') | Some(b'`') | Some(b',') | Some(b']') | Some(b'}') | Some(b'%') => {
                Err(self.syntax())
            }
            Some(_) => {
                let (end, stop) = self.scan_plain_line(start, false);
                if matches!(stop, Stop::Colon(_)) {
                    return Err(self.syntax());
                }
                self.finish_plain_scalar(start, end, stop, indent + 1, false)
            }
            None => self.parse_indented_value(after_colon, indent),
        }
    }

    /// A mapping value written on the lines after its key: a nested node indented more than the
    /// key, a sequence at the key's indentation, or nothing.
    fn parse_indented_value(&mut self, after_colon: usize, indent: usize) -> Result<Node, Error> {
        self.finish_line()?;
        let null = Node {
            value: Value::Null,
            span: span(after_colon, after_colon),
        };
        let Some(index) = self.next_content_line(self.containing(self.pos))? else {
            self.pos = self.text_end;
            return Ok(null);
        };
        let line = self.lines[index];
        if line.indent > indent {
            self.pos = line.start + line.indent;
            return self.parse_block_node(indent + 1);
        }
        let content = line.start + line.indent;
        if line.indent == indent && self.byte(content) == Some(b'-') && self.indicator_at(content) {
            self.pos = content;
            return self.parse_block_sequence(indent);
        }
        self.pos = line.start;
        Ok(null)
    }

    fn parse_block_sequence(&mut self, indent: usize) -> Result<Node, Error> {
        let start = self.pos;
        self.enter(start)?;
        let mut items = Vec::new();
        loop {
            // self.pos is at the dash.
            let after_dash = self.pos + 1;
            self.pos = after_dash;
            self.skip_spaces();
            let at_end = self.pos >= self.line_end(self.pos);
            let item = if at_end || self.byte(self.pos) == Some(b'#') {
                self.finish_line()?;
                match self.next_content_line(self.containing(self.pos))? {
                    Some(index) if self.lines[index].indent > indent => {
                        let line = self.lines[index];
                        self.pos = line.start + line.indent;
                        self.parse_block_node(indent + 1)?
                    }
                    Some(index) => {
                        self.pos = self.lines[index].start;
                        Node {
                            value: Value::Null,
                            span: span(after_dash, after_dash),
                        }
                    }
                    None => {
                        self.pos = self.text_end;
                        Node {
                            value: Value::Null,
                            span: span(after_dash, after_dash),
                        }
                    }
                }
            } else {
                self.parse_block_node(indent + 1)?
            };
            items.push(item);
            let Some(index) = self.next_content_line(self.containing(self.pos))? else {
                self.pos = self.text_end;
                break;
            };
            let line = self.lines[index];
            if line.indent < indent {
                self.pos = line.start;
                break;
            }
            if line.indent > indent {
                return Err(self.syntax());
            }
            let content = line.start + indent;
            if self.byte(content) != Some(b'-') || !self.indicator_at(content) {
                self.pos = line.start;
                break;
            }
            self.pos = content;
        }
        self.leave();
        let end = items.last().map_or(start, Node::end);
        Ok(Node {
            value: Value::Sequence(items),
            span: span(start, end),
        })
    }

    // ----- plain scalars ------------------------------------------------------------------------

    /// Scans a plain scalar on one line from `from`. Returns the end of its value, excluding
    /// trailing spaces, and what stopped it.
    fn scan_plain_line(&self, from: usize, flow: bool) -> (usize, Stop) {
        let line_end = self.line_end(from);
        let mut pos = from;
        let mut end = from;
        while pos < line_end {
            let byte = self.byte(pos);
            match byte {
                Some(b':') => {
                    let next = self.byte(pos + 1);
                    if pos + 1 >= line_end
                        || Self::is_space(next)
                        || (flow && matches!(next, Some(b',') | Some(b']') | Some(b'}')))
                    {
                        return (end, Stop::Colon(pos));
                    }
                }
                Some(b'#') if pos > from && Self::is_space(self.byte(pos - 1)) => {
                    return (end, Stop::Comment);
                }
                Some(b',') | Some(b'[') | Some(b']') | Some(b'{') | Some(b'}') if flow => {
                    return (end, Stop::Flow(pos));
                }
                _ => {}
            }
            pos += 1;
            if !Self::is_space(byte) {
                end = pos;
            }
        }
        (end, Stop::LineEnd)
    }

    /// Completes a plain scalar whose first line ran from `start` to `end`, folding continuation
    /// lines indented at least `min_indent`. Returns with `self.pos` at the next line start in
    /// block context, or after the last value byte in flow context.
    fn finish_plain_scalar(
        &mut self,
        start: usize,
        end: usize,
        stop: Stop,
        min_indent: usize,
        flow: bool,
    ) -> Result<Node, Error> {
        let mut text = self.text(start, end)?.to_owned();
        let mut last_end = end;
        let mut index = self.containing(start) + 1;
        let mut stopped = matches!(stop, Stop::Comment | Stop::Flow(_));
        let mut empties = 0;
        while !stopped {
            let Some(line) = self.line(index) else {
                break;
            };
            self.visit(line)?;
            if self.is_blank(line) {
                empties += 1;
                index += 1;
                continue;
            }
            if line.indent < min_indent || self.is_comment(line) {
                break;
            }
            let mut from = line.start + line.indent;
            while Self::is_space(self.byte(from)) {
                from += 1;
            }
            if flow && matches!(self.byte(from), Some(b',') | Some(b']') | Some(b'}')) {
                break;
            }
            let (line_value_end, line_stop) = self.scan_plain_line(from, flow);
            match line_stop {
                Stop::Colon(_) => return Err(self.syntax()),
                Stop::Flow(at) if matches!(self.byte(at), Some(b'[') | Some(b'{')) => {
                    return Err(self.syntax());
                }
                Stop::Comment | Stop::Flow(_) => stopped = true,
                Stop::LineEnd => {}
            }
            if empties == 0 {
                text.push(' ');
            } else {
                text.extend(std::iter::repeat_n('\n', empties));
            }
            empties = 0;
            text.push_str(self.text(from, line_value_end)?);
            last_end = line_value_end;
            index += 1;
        }
        let node = match resolve_plain(&text) {
            Resolution::Value(value) => Node {
                value,
                span: span(start, last_end),
            },
            Resolution::Ambiguous | Resolution::OutOfRange if self.lenient => Node {
                value: Value::String(text),
                span: span(start, last_end),
            },
            Resolution::Ambiguous => {
                return Err(self.error(DiagnosticCode::YamlAmbiguousScalar, start, last_end));
            }
            Resolution::OutOfRange => {
                return Err(self.error(DiagnosticCode::YamlNumberOutOfRange, start, last_end));
            }
        };
        self.pos = if flow {
            last_end
        } else {
            self.next_line_start(last_end)
        };
        Ok(node)
    }

    // ----- quoted scalars -----------------------------------------------------------------------

    /// A single- or double-quoted scalar at `self.pos`, which may continue on lines indented at
    /// least `min_indent`. Returns with `self.pos` after the closing quote.
    fn parse_quoted(&mut self, min_indent: usize) -> Result<Node, Error> {
        let start = self.pos;
        let quote = self.byte(start).unwrap_or(b'"');
        let double = quote == b'"';
        let mut pos = start + 1;
        let mut text = String::new();
        let mut bad_escape = false;
        loop {
            let line_end = self.line_end(pos);
            if pos >= line_end {
                // Line folding: trailing spaces go, a single break becomes a space, and each
                // further empty line becomes a newline.
                if pos >= self.text_end {
                    return Err(self.syntax());
                }
                let escaped_break = double && text.ends_with('\\');
                if escaped_break {
                    text.pop();
                } else {
                    let trimmed = text.trim_end_matches([' ', '\t']).len();
                    text.truncate(trimmed);
                }
                let mut index = self.containing(pos) + 1;
                let mut empties = 0;
                let next = loop {
                    let Some(line) = self.line(index) else {
                        return Err(self.syntax());
                    };
                    self.visit(line)?;
                    if self.is_blank(line) {
                        empties += 1;
                        index += 1;
                        continue;
                    }
                    if line.indent < min_indent {
                        return Err(self.syntax());
                    }
                    break line;
                };
                if empties > 0 {
                    text.extend(std::iter::repeat_n('\n', empties));
                } else if !escaped_break {
                    text.push(' ');
                }
                pos = next.start;
                while Self::is_space(self.byte(pos)) {
                    pos += 1;
                }
                continue;
            }
            let Some(byte) = self.byte(pos) else {
                return Err(self.syntax());
            };
            if byte == quote {
                if !double && self.byte(pos + 1) == Some(b'\'') {
                    text.push('\'');
                    pos += 2;
                    continue;
                }
                pos += 1;
                break;
            }
            if double && byte == b'\\' {
                if pos + 1 >= line_end {
                    // An escaped line break: the backslash stays as a marker for the fold above.
                    text.push('\\');
                    pos += 1;
                    continue;
                }
                let (ch, len) = self.parse_escape(pos)?;
                match ch {
                    Some(ch) => text.push(ch),
                    None => bad_escape = true,
                }
                pos += len;
                continue;
            }
            // Copy one UTF-8 sequence.
            let len = utf8_len(byte);
            text.push_str(self.text(pos, pos + len)?);
            pos += len;
        }
        if bad_escape {
            return Err(self.unsupported(start, pos));
        }
        self.pos = pos;
        Ok(Node {
            value: Value::String(text),
            span: span(start, pos),
        })
    }

    /// The character a double-quoted escape at `pos` produces and its length in bytes. `None`
    /// means the escape is valid YAML but produces U+0000 or a surrogate, which the subset
    /// rejects.
    fn parse_escape(&self, pos: usize) -> Result<(Option<char>, usize), Error> {
        let code = self.byte(pos + 1).ok_or_else(|| self.syntax())?;
        let simple = match code {
            b'0' => return Ok((None, 2)),
            b'a' => '\u{7}',
            b'b' => '\u{8}',
            b't' | b'\t' => '\t',
            b'n' => '\n',
            b'v' => '\u{b}',
            b'f' => '\u{c}',
            b'r' => '\r',
            b'e' => '\u{1b}',
            b' ' => ' ',
            b'"' => '"',
            b'/' => '/',
            b'\\' => '\\',
            b'N' => '\u{85}',
            b'_' => '\u{a0}',
            b'L' => '\u{2028}',
            b'P' => '\u{2029}',
            b'x' => return self.parse_hex_escape(pos, 2),
            b'u' => return self.parse_hex_escape(pos, 4),
            b'U' => return self.parse_hex_escape(pos, 8),
            _ => return Err(self.syntax()),
        };
        Ok((Some(simple), 2))
    }

    fn parse_hex_escape(&self, pos: usize, digits: usize) -> Result<(Option<char>, usize), Error> {
        let hex = self.text(pos + 2, pos + 2 + digits)?;
        if hex.len() != digits || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(self.syntax());
        }
        let value = u32::from_str_radix(hex, 16).map_err(|_| self.syntax())?;
        let ch = match char::from_u32(value) {
            Some('\0') | None => None,
            Some(ch) => Some(ch),
        };
        Ok((ch, 2 + digits))
    }

    // ----- block scalars ------------------------------------------------------------------------

    /// A literal or folded block scalar whose header is at `self.pos`. Content lines are indented
    /// at least `min_indent`. Returns with `self.pos` at the line after the last content line.
    fn parse_block_scalar(&mut self, min_indent: usize) -> Result<Node, Error> {
        let header_start = self.pos;
        let literal = self.byte(header_start) == Some(b'|');
        let mut pos = header_start + 1;
        let mut chomp = Chomp::Clip;
        let mut chomp_seen = false;
        let mut indicator = false;
        loop {
            match self.byte(pos) {
                Some(b'-') | Some(b'+') if !chomp_seen => {
                    chomp = if self.byte(pos) == Some(b'-') {
                        Chomp::Strip
                    } else {
                        Chomp::Keep
                    };
                    chomp_seen = true;
                }
                Some(b'1'..=b'9') if !indicator => indicator = true,
                _ => break,
            }
            pos += 1;
        }
        let header_end = pos;
        if indicator {
            return Err(self.unsupported(header_start, header_end));
        }
        self.pos = header_end;
        self.finish_line()?;

        // Content: the first non-blank line sets the indentation; blank lines before it may not
        // be more indented.
        let mut index = self.containing(self.pos);
        let mut leading_blank = 0;
        let mut content_indent = None;
        let mut probe = index;
        while let Some(line) = self.line(probe) {
            self.visit(line)?;
            if self.is_blank(line) {
                leading_blank += 1;
                probe += 1;
                continue;
            }
            if line.indent >= min_indent {
                content_indent = Some(line.indent);
            }
            break;
        }
        let mut lines: Vec<String> = Vec::new();
        let mut pending = 0;
        let mut last_content_end = None;
        if let Some(content_indent) = content_indent {
            for _ in 0..leading_blank {
                if let Some(line) = self.line(index) {
                    if line.indent > content_indent {
                        return Err(self.syntax());
                    }
                    lines.push(String::new());
                }
                index += 1;
            }
            while let Some(line) = self.line(index) {
                self.visit(line)?;
                if self.is_blank(line) {
                    pending += 1;
                    index += 1;
                    continue;
                }
                if line.indent < content_indent {
                    break;
                }
                for _ in 0..pending {
                    lines.push(String::new());
                }
                pending = 0;
                lines.push(self.text(line.start + content_indent, line.end)?.to_owned());
                last_content_end = Some(line.end);
                index += 1;
            }
        } else {
            pending = leading_blank;
        }

        let value = block_scalar_value(&lines, pending, literal, chomp);
        let end = last_content_end.unwrap_or(header_end);
        self.pos = match last_content_end {
            Some(end) => self.next_line_start(end),
            None => self.pos,
        };
        Ok(Node {
            value: Value::String(value),
            span: span(header_start, end),
        })
    }

    // ----- flow collections ---------------------------------------------------------------------

    /// Skips spaces, comments and line breaks inside a flow collection. Continuation lines must be
    /// indented at least `min_indent`.
    fn skip_flow_space(&mut self, min_indent: usize) -> Result<(), Error> {
        loop {
            self.skip_spaces();
            let line_end = self.line_end(self.pos);
            if self.pos < line_end && self.byte(self.pos) != Some(b'#') {
                return Ok(());
            }
            if self.pos >= self.text_end {
                return Ok(());
            }
            let index = self.containing(self.pos) + 1;
            let Some(line) = self.line(index) else {
                self.pos = self.text_end;
                return Ok(());
            };
            self.visit(line)?;
            if !self.is_blank(line) && !self.is_comment(line) && line.indent < min_indent {
                return Err(self.syntax());
            }
            self.pos = line.start + line.indent;
        }
    }

    fn parse_flow_node(&mut self, min_indent: usize) -> Result<Node, Error> {
        match self.byte(self.pos) {
            Some(b'[') => self.parse_flow_sequence(min_indent),
            Some(b'{') => self.parse_flow_mapping(min_indent),
            _ => Err(self.syntax()),
        }
    }

    /// A node inside a flow collection at `self.pos`, which isn't a flow indicator. Returns with
    /// `self.pos` after its last byte.
    fn parse_flow_value(&mut self, min_indent: usize) -> Result<Node, Error> {
        let start = self.pos;
        match self.byte(start) {
            Some(b'&') | Some(b'*') | Some(b'!') => Err(self.unsupported_token(start)),
            Some(b'?') if self.indicator_at(start) => Err(self.unsupported(start, start + 1)),
            Some(b'[') | Some(b'{') => self.parse_flow_node(min_indent),
            Some(b'"') | Some(b'\'') => self.parse_quoted(min_indent),
            Some(b'|') | Some(b'>') | Some(b'@') | Some(b'`') | Some(b'%') | Some(b'#') => {
                Err(self.syntax())
            }
            Some(b'-') | Some(b':') if self.indicator_at(start) => Err(self.syntax()),
            Some(_) => {
                let (end, stop) = self.scan_plain_line(start, true);
                if let Stop::Flow(at) = stop
                    && matches!(self.byte(at), Some(b'[') | Some(b'{'))
                {
                    return Err(self.syntax());
                }
                if let Stop::Colon(colon) = stop {
                    let node = self.finish_plain_scalar(start, end, Stop::Comment, 0, true)?;
                    self.pos = colon;
                    return Ok(node);
                }
                self.finish_plain_scalar(start, end, stop, min_indent, true)
            }
            None => Err(self.syntax()),
        }
    }

    fn parse_flow_sequence(&mut self, min_indent: usize) -> Result<Node, Error> {
        let open = self.pos;
        self.enter(open)?;
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_flow_space(min_indent)?;
            match self.byte(self.pos) {
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                Some(b',') | None => return Err(self.syntax()),
                _ => {}
            }
            let item = self.parse_flow_value(min_indent)?;
            let item = self.maybe_flow_pair(item, min_indent)?;
            items.push(item);
            self.skip_flow_space(min_indent)?;
            match self.byte(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.syntax()),
            }
        }
        self.leave();
        Ok(Node {
            value: Value::Sequence(items),
            span: span(open, self.pos),
        })
    }

    /// Inside a flow sequence, `key: value` is a mapping with one entry.
    fn maybe_flow_pair(&mut self, node: Node, min_indent: usize) -> Result<Node, Error> {
        let Some(colon) = self.flow_colon(self.pos, self.json_like(node.start())) else {
            return Ok(node);
        };
        let key = self.flow_key(&node)?;
        self.enter(node.start())?;
        self.pos = colon + 1;
        let value = self.parse_flow_pair_value(colon, min_indent)?;
        self.leave();
        let end = value.end();
        Ok(Node {
            value: Value::Mapping(vec![Entry {
                key: key.text,
                key_span: key.span,
                value,
            }]),
            span: span(node.start(), end),
        })
    }

    /// A `:` after a flow key. After a plain key it needs a following space, line end or flow
    /// indicator; after a quoted key or a collection, as in JSON, anything may follow.
    fn flow_colon(&self, pos: usize, json_like: bool) -> Option<usize> {
        let mut pos = pos;
        while Self::is_space(self.byte(pos)) {
            pos += 1;
        }
        if self.byte(pos) != Some(b':') || pos >= self.line_end(pos) {
            return None;
        }
        let next = self.byte(pos + 1);
        if json_like
            || pos + 1 >= self.line_end(pos)
            || Self::is_space(next)
            || matches!(
                next,
                Some(b',') | Some(b']') | Some(b'}') | Some(b'[') | Some(b'{')
            )
        {
            Some(pos)
        } else {
            None
        }
    }

    /// Whether the node starting at `start` is written like JSON: quoted, or a collection.
    fn json_like(&self, start: usize) -> bool {
        matches!(
            self.byte(start),
            Some(b'"') | Some(b'\'') | Some(b'[') | Some(b'{')
        )
    }

    fn flow_key(&self, node: &Node) -> Result<Key, Error> {
        match &node.value {
            Value::String(text) if text == "<<" => Err(self.unsupported(node.start(), node.end())),
            Value::String(text) => Ok(Key {
                text: text.clone(),
                span: node.span,
            }),
            Value::Sequence(_) | Value::Mapping(_) => {
                Err(self.unsupported(node.start(), node.end()))
            }
            _ => Err(self.error(
                DiagnosticCode::YamlAmbiguousScalar,
                node.start(),
                node.end(),
            )),
        }
    }

    /// The value after a flow entry's colon at `colon`, or an empty node when none follows.
    fn parse_flow_pair_value(&mut self, colon: usize, min_indent: usize) -> Result<Node, Error> {
        self.skip_flow_space(min_indent)?;
        match self.byte(self.pos) {
            Some(b',') | Some(b']') | Some(b'}') | None => Ok(Node {
                value: Value::Null,
                span: span(colon + 1, colon + 1),
            }),
            _ => {
                let value = self.parse_flow_value(min_indent)?;
                if self
                    .flow_colon(self.pos, self.json_like(value.start()))
                    .is_some()
                {
                    return Err(self.syntax());
                }
                Ok(value)
            }
        }
    }

    fn parse_flow_mapping(&mut self, min_indent: usize) -> Result<Node, Error> {
        let open = self.pos;
        self.enter(open)?;
        self.pos += 1;
        let mut entries: Vec<Entry> = Vec::new();
        let mut seen = HashSet::new();
        loop {
            self.skip_flow_space(min_indent)?;
            match self.byte(self.pos) {
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(b',') | None => return Err(self.syntax()),
                Some(b':') => return Err(self.syntax()),
                _ => {}
            }
            let key_node = self.parse_flow_value(min_indent)?;
            let key = self.flow_key(&key_node)?;
            if !seen.insert(key.text.clone()) {
                return Err(self.error(
                    DiagnosticCode::YamlDuplicateKey,
                    key.span.start as usize,
                    key.span.end as usize,
                ));
            }
            let value = match self.flow_colon(self.pos, self.json_like(key_node.start())) {
                Some(colon) => {
                    self.pos = colon + 1;
                    let outer = self.enter_member(&key.text);
                    let value = self.parse_flow_pair_value(colon, min_indent);
                    self.lenient = outer;
                    value?
                }
                None => Node {
                    value: Value::Null,
                    span: span(key_node.end(), key_node.end()),
                },
            };
            entries.push(Entry {
                key: key.text,
                key_span: key.span,
                value,
            });
            self.skip_flow_space(min_indent)?;
            match self.byte(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.syntax()),
            }
        }
        self.leave();
        Ok(Node {
            value: Value::Mapping(entries),
            span: span(open, self.pos),
        })
    }
}

/// The length of the UTF-8 sequence that starts with `byte`.
fn utf8_len(byte: u8) -> usize {
    match byte {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        _ => 4,
    }
}

/// Joins block scalar content lines, folding when the scalar isn't literal, and applies the
/// chomping indicator to the `trailing` empty lines after the last content line.
fn block_scalar_value(lines: &[String], trailing: usize, literal: bool, chomp: Chomp) -> String {
    let mut out = String::new();
    if literal {
        out.push_str(&lines.join("\n"));
    } else {
        let is_text = |line: &String| !line.starts_with([' ', '\t']) && !line.is_empty();
        let mut i = 0;
        while i < lines.len() {
            if i > 0 {
                let mut empties = 0;
                while i < lines.len() && lines[i].is_empty() {
                    empties += 1;
                    i += 1;
                }
                if i >= lines.len() {
                    break;
                }
                let previous = lines.get(i - empties - 1).is_some_and(is_text);
                let next = is_text(&lines[i]);
                let breaks = match (previous && next, empties) {
                    (true, 0) => {
                        out.push(' ');
                        0
                    }
                    (true, n) => n,
                    (false, n) => n + 1,
                };
                out.extend(std::iter::repeat_n('\n', breaks));
            }
            out.push_str(&lines[i]);
            i += 1;
        }
    }
    let has_content = !lines.is_empty();
    match chomp {
        Chomp::Strip => {}
        Chomp::Clip => {
            if has_content {
                out.push('\n');
            }
        }
        Chomp::Keep => {
            let breaks = if has_content { trailing + 1 } else { trailing };
            out.extend(std::iter::repeat_n('\n', breaks));
        }
    }
    out
}

pub(crate) enum Resolution {
    Value(Value),
    Ambiguous,
    OutOfRange,
}

/// Resolves a plain scalar's folded text by the first matching rule of the subset's table.
pub(crate) fn resolve_plain(text: &str) -> Resolution {
    if text.is_empty() {
        return Resolution::Value(Value::Null);
    }
    match text {
        "true" => return Resolution::Value(Value::Bool(true)),
        "false" => return Resolution::Value(Value::Bool(false)),
        "null" => return Resolution::Value(Value::Null),
        _ => {}
    }
    if is_integer_literal(text) {
        return match text.parse::<i64>() {
            Ok(value) if value.abs() <= MAX_INTEGER => Resolution::Value(Value::Integer(value)),
            _ => Resolution::OutOfRange,
        };
    }
    if is_number_literal(text) {
        return match text.parse::<f64>() {
            Ok(value) if value.is_finite() => Resolution::Value(Value::Number(value)),
            _ => Resolution::OutOfRange,
        };
    }
    let lower = text.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "y" | "yes" | "n" | "no" | "on" | "off" | "true" | "false" | "null"
    ) || text == "~"
    {
        return Resolution::Ambiguous;
    }
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let mut chars = unsigned.chars();
    match (chars.next(), chars.next()) {
        (Some(first), _) if first.is_ascii_digit() => return Resolution::Ambiguous,
        (Some('.'), Some(second)) if second.is_ascii_digit() => return Resolution::Ambiguous,
        _ => {}
    }
    let lower_unsigned = unsigned.to_ascii_lowercase();
    if lower_unsigned == ".inf" || lower_unsigned == ".nan" {
        return Resolution::Ambiguous;
    }
    Resolution::Value(Value::String(text.to_owned()))
}

/// `-?(0|[1-9][0-9]*)`
fn is_integer_literal(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let mut bytes = digits.bytes();
    match bytes.next() {
        Some(b'0') => digits.len() == 1,
        Some(b'1'..=b'9') => bytes.all(|b| b.is_ascii_digit()),
        _ => false,
    }
}

/// `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][-+]?[0-9]+)?`
fn is_number_literal(text: &str) -> bool {
    let rest = text.strip_prefix('-').unwrap_or(text);
    let bytes = rest.as_bytes();
    let mut i = 0;
    match bytes.first() {
        Some(b'0') => i = 1,
        Some(b'1'..=b'9') => {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        _ => return false,
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let fraction_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == fraction_start {
            return false;
        }
    }
    if matches!(bytes.get(i), Some(b'e') | Some(b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'-') | Some(b'+')) {
            i += 1;
        }
        let exponent_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exponent_start {
            return false;
        }
    }
    i == bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_text(text: &str) -> Result<Node, Error> {
        parse_nested(text.as_bytes(), 0, text.len(), MAX_DEPTH)
    }

    fn mapping(node: &Node) -> &[Entry] {
        match &node.value {
            Value::Mapping(entries) => entries,
            other => panic!("not a mapping: {other:?}"),
        }
    }

    fn string(node: &Node) -> &str {
        match &node.value {
            Value::String(text) => text,
            other => panic!("not a string: {other:?}"),
        }
    }

    fn get<'a>(node: &'a Node, key: &str) -> &'a Node {
        &mapping(node)
            .iter()
            .find(|entry| entry.key == key)
            .unwrap_or_else(|| panic!("no key {key}"))
            .value
    }

    fn parse_frontmatter_text(text: &str) -> Result<Node, Error> {
        parse_frontmatter(text.as_bytes(), 0, text.len(), MAX_DEPTH, &["defined"])
    }

    #[test]
    fn an_undefined_members_value_reads_ambiguous_scalars_and_large_numbers_as_strings() {
        let node = parse_frontmatter_text(
            "created: 2026-12-17T10:00\nseen:\n  - yes\n  - 99999999999999999999\nsource: {at: .inf, 2026-12: x}\nnested:\n  0755: on\ncount: 3\n",
        )
        .unwrap();
        assert_eq!(string(get(&node, "created")), "2026-12-17T10:00");
        let Value::Sequence(seen) = &get(&node, "seen").value else {
            panic!("not a sequence");
        };
        assert_eq!(string(&seen[0]), "yes");
        assert_eq!(string(&seen[1]), "99999999999999999999");
        assert_eq!(string(get(get(&node, "source"), "at")), ".inf");
        assert_eq!(string(get(get(&node, "source"), "2026-12")), "x");
        assert_eq!(string(get(get(&node, "nested"), "0755")), "on");
        // What resolves without ambiguity keeps its type.
        assert_eq!(get(&node, "count").value, Value::Integer(3));
    }

    #[test]
    fn a_defined_members_value_and_every_top_level_key_stay_strict() {
        let text = "defined: 2026-12-17\n";
        let error = parse_frontmatter_text(text).unwrap_err();
        assert_eq!(error.code, DiagnosticCode::YamlAmbiguousScalar);
        assert_eq!(error.span, span(9, 19));
        let error = parse_frontmatter_text("2026: x\n").unwrap_err();
        assert_eq!(error.code, DiagnosticCode::YamlAmbiguousScalar);
        // Leniency ends with the undefined member's value.
        let error = parse_frontmatter_text("created: {a: yes}\ndefined: no\n").unwrap_err();
        assert_eq!(error.code, DiagnosticCode::YamlAmbiguousScalar);
        assert_eq!(error.span, span(27, 29));
        // A plain key that resolves to something other than a string is still refused.
        let error = parse_frontmatter_text("created:\n  1: one\n").unwrap_err();
        assert_eq!(error.code, DiagnosticCode::YamlAmbiguousScalar);
        // The settings file and flow blocks read no member leniently.
        assert_eq!(
            parse_text("created: 2026-12-17\n").unwrap_err().code,
            DiagnosticCode::YamlAmbiguousScalar
        );
    }

    #[test]
    fn folds_multi_line_plain_scalars() {
        let node = parse_text("a: one\n  two\n\n  three\nb: x\n").unwrap();
        assert_eq!(string(get(&node, "a")), "one two\nthree");
        assert_eq!(get(&node, "a").span, span(3, 21));
        assert_eq!(string(get(&node, "b")), "x");
    }

    #[test]
    fn a_continuation_line_with_a_mapping_indicator_is_a_syntax_error() {
        let error = parse_text("a: one\n  two: three\n").unwrap_err();
        assert_eq!(error.code, DiagnosticCode::YamlSyntax);
        assert_eq!(error.span, span(0, 20));
    }

    #[test]
    fn folds_quoted_scalars_across_lines() {
        let node = parse_text("a: \"one\n  two\n\n  three\"\nb: 'it''s\n  here'\n").unwrap();
        assert_eq!(string(get(&node, "a")), "one two\nthree");
        assert_eq!(string(get(&node, "b")), "it's here");
        let escaped = parse_text("a: \"one\\\n  two\"\n").unwrap();
        assert_eq!(string(get(&escaped, "a")), "onetwo");
    }

    #[test]
    fn block_scalars_fold_and_chomp() {
        let node = parse_text(
            "lit: |\n  a\n   b\n\n  c\n\nfold: >\n  a\n  b\n\n  c\n   d\n  e\nstrip: |-\n  x\n\nkeep: |+\n  x\n\n\nnext: 1\n",
        )
        .unwrap();
        assert_eq!(string(get(&node, "lit")), "a\n b\n\nc\n");
        assert_eq!(string(get(&node, "fold")), "a b\nc\n d\ne\n");
        assert_eq!(string(get(&node, "strip")), "x");
        assert_eq!(string(get(&node, "keep")), "x\n\n\n");
        assert_eq!(get(&node, "next").value, Value::Integer(1));
    }

    #[test]
    fn an_empty_block_scalar_spans_its_header() {
        let node = parse_text("a: |\nb: 1\n").unwrap();
        assert_eq!(string(get(&node, "a")), "");
        assert_eq!(get(&node, "a").span, span(3, 4));
    }

    #[test]
    fn sequences_nest_compactly_and_at_the_key_indentation() {
        let node = parse_text("a:\n- - x\n  - q\n- k: v\n  j: w\n-\n- \"z\"\n").unwrap();
        let Value::Sequence(items) = &get(&node, "a").value else {
            panic!("not a sequence");
        };
        assert_eq!(items.len(), 4);
        assert!(matches!(&items[0].value, Value::Sequence(inner) if inner.len() == 2));
        assert_eq!(mapping(&items[1]).len(), 2);
        assert_eq!(items[2].value, Value::Null);
        assert_eq!(items[2].span, span(30, 30));
        assert_eq!(string(&items[3]), "z");
        assert_eq!(get(&node, "a").span, span(3, 36));
    }

    #[test]
    fn flow_collections_take_pairs_trailing_commas_and_comments() {
        let node =
            parse_text("a: [x, {b: 1, c}, k: v, ]  # note\nd: {\n  e: [1,\n    2],\n }\n").unwrap();
        let Value::Sequence(items) = &get(&node, "a").value else {
            panic!("not a sequence");
        };
        assert_eq!(items.len(), 3);
        assert_eq!(mapping(&items[1])[1].value.value, Value::Null);
        assert_eq!(mapping(&items[2])[0].key, "k");
        assert_eq!(items[2].span, span(18, 22));
        let Value::Sequence(inner) = &get(get(&node, "d"), "e").value else {
            panic!("not a sequence");
        };
        assert_eq!(inner.len(), 2);
    }

    #[test]
    fn a_top_level_scalar_or_flow_node_parses() {
        assert_eq!(
            parse_text("hello\n").unwrap().value,
            Value::String("hello".into())
        );
        assert!(matches!(
            parse_text("[1, 2]\n").unwrap().value,
            Value::Sequence(_)
        ));
        assert_eq!(parse_text("").unwrap().span, span(0, 0));
        assert_eq!(parse_text("# only a comment\n").unwrap().value, Value::Null);
    }

    #[test]
    fn rejects_what_the_subset_forbids() {
        let cases: &[(&str, DiagnosticCode, (usize, usize))] = &[
            ("a: b\nc\n", DiagnosticCode::YamlSyntax, (0, 7)),
            ("a: b\n  c: d\n", DiagnosticCode::YamlSyntax, (0, 12)),
            ("a: [b\n", DiagnosticCode::YamlSyntax, (0, 6)),
            ("a: \"b\n", DiagnosticCode::YamlSyntax, (0, 6)),
            ("a: \"\\q\"\n", DiagnosticCode::YamlSyntax, (0, 8)),
            ("a: b: c\n", DiagnosticCode::YamlSyntax, (0, 8)),
            ("a: @b\n", DiagnosticCode::YamlSyntax, (0, 6)),
            ("\ta: b\n", DiagnosticCode::YamlSyntax, (0, 6)),
            ("a: - b\n", DiagnosticCode::YamlSyntax, (0, 7)),
            ("a: b\n... \n", DiagnosticCode::YamlUnsupported, (5, 8)),
            ("a: &x b\n", DiagnosticCode::YamlUnsupported, (3, 5)),
            ("a: *x\n", DiagnosticCode::YamlUnsupported, (3, 5)),
            ("a: !t b\n", DiagnosticCode::YamlUnsupported, (3, 5)),
            ("[a]: b\n", DiagnosticCode::YamlUnsupported, (0, 3)),
            ("a: {[x]: 1}\n", DiagnosticCode::YamlUnsupported, (4, 7)),
            ("a: {<<: {}}\n", DiagnosticCode::YamlUnsupported, (4, 6)),
            ("\"<<\": 1\n", DiagnosticCode::YamlUnsupported, (0, 4)),
            ("a: >2\n  x\n", DiagnosticCode::YamlUnsupported, (3, 5)),
            ("a: \"\\x00\"\n", DiagnosticCode::YamlUnsupported, (3, 9)),
            ("a: 1\n\"a\": 2\n", DiagnosticCode::YamlDuplicateKey, (5, 8)),
            (
                "a: {b: 1, b: 2}\n",
                DiagnosticCode::YamlDuplicateKey,
                (10, 11),
            ),
            ("a: Yes\n", DiagnosticCode::YamlAmbiguousScalar, (3, 6)),
            ("a: .5\n", DiagnosticCode::YamlAmbiguousScalar, (3, 5)),
            ("a: +1\n", DiagnosticCode::YamlAmbiguousScalar, (3, 5)),
            ("a: -.NaN\n", DiagnosticCode::YamlAmbiguousScalar, (3, 8)),
            ("true: 1\n", DiagnosticCode::YamlAmbiguousScalar, (0, 4)),
            ("a: [1: x]\n", DiagnosticCode::YamlAmbiguousScalar, (4, 5)),
            (
                "a: -9007199254740992\n",
                DiagnosticCode::YamlNumberOutOfRange,
                (3, 20),
            ),
            (
                "a: 1.5e400\n",
                DiagnosticCode::YamlNumberOutOfRange,
                (3, 10),
            ),
            (
                "a: [[[[[[[[1]]]]]]]]\n",
                DiagnosticCode::LimitExceeded,
                (10, 11),
            ),
            ("a: {\n  b: 1,\n}\n", DiagnosticCode::YamlSyntax, (0, 15)),
        ];
        for (text, code, (start, end)) in cases {
            let error = parse_text(text).unwrap_err();
            assert_eq!(
                (error.code, error.span),
                (*code, span(*start, *end)),
                "{text:?}"
            );
        }
    }

    #[test]
    fn plain_scalars_resolve_by_the_table() {
        let node = parse_text(
            "i: -0\nf: 1.5e3\nt: a-b # comment\nq: 'yes'\ne:\nu: null\nb: false\nd: -x\n",
        )
        .unwrap();
        assert_eq!(get(&node, "i").value, Value::Integer(0));
        assert_eq!(get(&node, "f").value, Value::Number(1500.0));
        assert_eq!(get(&node, "t").value, Value::String("a-b".into()));
        assert_eq!(get(&node, "q").value, Value::String("yes".into()));
        assert_eq!(get(&node, "e").value, Value::Null);
        assert_eq!(
            parse_text("n: 1\n").unwrap_err().code,
            DiagnosticCode::YamlAmbiguousScalar
        );
        assert_eq!(get(&node, "u").value, Value::Null);
        assert_eq!(get(&node, "b").value, Value::Bool(false));
        assert_eq!(get(&node, "d").value, Value::String("-x".into()));
        assert_eq!(
            parse_text("d: -\n").unwrap_err().code,
            DiagnosticCode::YamlSyntax
        );
        let error = parse_text("s: 12:30 # not a time\n").unwrap_err();
        assert_eq!(error.code, DiagnosticCode::YamlAmbiguousScalar);
        assert_eq!(error.span, span(3, 8));
    }

    #[test]
    fn eight_levels_of_block_nesting_pass_and_nine_fail() {
        let eight = "a:\n b:\n  c:\n   d:\n    e:\n     f:\n      g:\n       h: 1\n";
        parse_text(eight).unwrap();
        let nine = "a:\n b:\n  c:\n   d:\n    e:\n     f:\n      g:\n       h:\n        i: 1\n";
        let error = parse_text(nine).unwrap_err();
        assert_eq!(error.code, DiagnosticCode::LimitExceeded);
        assert_eq!(error.span, span(60, 61));
    }
}
