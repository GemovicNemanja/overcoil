//! `argv` blocks: `spec/format/parsing.md`.
//!
//! The Run block source is parsed as one strict JSON text with a hand-written reader, because
//! every diagnostic spans bytes of the original file and the contract rejects what lenient
//! readers accept: duplicate keys, escapes that produce U+0000 or a lone surrogate, and nesting
//! or arrays beyond the format's limits.

use std::collections::HashSet;

use crate::diagnostic::{ByteSpan, Diagnostic, DiagnosticCode, Severity};
use crate::yaml::span;

/// Arrays and objects may nest this deep.
pub(crate) const MAX_DEPTH: usize = 8;

/// An array may hold this many elements.
pub(crate) const MAX_ELEMENTS: usize = 256;

/// One element of a parsed `argv` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgvElement {
    /// A literal argument, never tokenized, expanded or interpolated.
    Literal(String),
    /// A parameter reference, `{"param": "<name>"}`, filled with the value's string form.
    Param(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool,
    Number,
    String(String),
    Array(Vec<JsonNode>),
    Object(Vec<(String, JsonNode)>),
}

#[derive(Debug, Clone, PartialEq)]
struct JsonNode {
    value: Json,
    start: usize,
    end: usize,
}

/// A problem that stops the block's remaining checks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct JsonError {
    code: DiagnosticCode,
    span: ByteSpan,
}

/// Parses and checks the block source at `file[start..end]`, the Run block's content lines up to
/// the closing fence line. `declared` is the set of declared parameter names, or `None` when
/// `params` isn't a list and references can't be checked.
pub(crate) fn check(
    file: &[u8],
    start: usize,
    end: usize,
    declared: Option<&HashSet<String>>,
) -> (Option<Vec<ArgvElement>>, Vec<Diagnostic>) {
    let node = match Reader::parse(file, start, end) {
        Ok(node) => node,
        Err(error) => {
            let message = match error.code {
                DiagnosticCode::LimitExceeded => {
                    "The argv block nests or lists more than the format allows.".to_owned()
                }
                _ => "The argv block isn\u{2019}t one strict JSON text.".to_owned(),
            };
            return (
                None,
                vec![Diagnostic {
                    code: error.code,
                    severity: Severity::Error,
                    span: error.span,
                    field: None,
                    message: Some(message),
                }],
            );
        }
    };
    let mut diagnostics = Vec::new();
    let elements = shape(&node, declared, &mut diagnostics);
    (elements, diagnostics)
}

/// The span of each top-level element of the block at `file[start..end]`, in order: what a
/// finding about one element points at. Empty when the block isn't a JSON array.
pub(crate) fn element_spans(file: &[u8], start: usize, end: usize) -> Vec<ByteSpan> {
    match Reader::parse(file, start, end) {
        Ok(JsonNode {
            value: Json::Array(items),
            ..
        }) => items
            .iter()
            .map(|item| span(item.start, item.end))
            .collect(),
        _ => Vec::new(),
    }
}

fn error(code: DiagnosticCode, start: usize, end: usize, message: &str) -> Diagnostic {
    Diagnostic {
        code,
        severity: Severity::Error,
        span: span(start, end),
        field: None,
        message: Some(message.to_owned()),
    }
}

fn shape(
    node: &JsonNode,
    declared: Option<&HashSet<String>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vec<ArgvElement>> {
    let Json::Array(items) = &node.value else {
        diagnostics.push(error(
            DiagnosticCode::ArgvShapeInvalid,
            node.start,
            node.end,
            "An argv block is a non-empty JSON array: the program, then its arguments.",
        ));
        return None;
    };
    let Some((program, arguments)) = items.split_first() else {
        diagnostics.push(error(
            DiagnosticCode::ArgvShapeInvalid,
            node.start,
            node.end,
            "An argv block is a non-empty JSON array: the program, then its arguments.",
        ));
        return None;
    };
    let mut elements = Vec::with_capacity(items.len());
    let mut valid = true;
    match &program.value {
        Json::String(text) => match program_problem(text) {
            Some(problem) => {
                diagnostics.push(error(
                    DiagnosticCode::ArgvProgramInvalid,
                    program.start,
                    program.end,
                    problem,
                ));
                valid = false;
            }
            None => elements.push(ArgvElement::Literal(text.clone())),
        },
        _ => {
            diagnostics.push(error(
                DiagnosticCode::ArgvProgramInvalid,
                program.start,
                program.end,
                "The first element is the program: a string holding an absolute path or a bare name, never a parameter reference.",
            ));
            valid = false;
        }
    }
    for argument in arguments {
        match &argument.value {
            Json::String(text) => elements.push(ArgvElement::Literal(text.clone())),
            Json::Object(members) => match parameter_reference(members) {
                Some((name, name_node)) => {
                    if let Some(declared) = declared
                        && !declared.contains(name)
                    {
                        diagnostics.push(error(
                            DiagnosticCode::ArgvParamUndeclared,
                            name_node.start,
                            name_node.end,
                            "This reference names no declared parameter; names are compared exactly.",
                        ));
                        valid = false;
                    }
                    elements.push(ArgvElement::Param(name.clone()));
                }
                None => {
                    diagnostics.push(error(
                        DiagnosticCode::ArgvShapeInvalid,
                        argument.start,
                        argument.end,
                        "An argument is a string or exactly {\"param\": \"<name>\"}.",
                    ));
                    valid = false;
                }
            },
            _ => {
                diagnostics.push(error(
                    DiagnosticCode::ArgvShapeInvalid,
                    argument.start,
                    argument.end,
                    "An argument is a string or exactly {\"param\": \"<name>\"}.",
                ));
                valid = false;
            }
        }
    }
    valid.then_some(elements)
}

/// Why a program string isn't an absolute path or a bare name.
fn program_problem(text: &str) -> Option<&'static str> {
    if text.is_empty() {
        return Some("The program can\u{2019}t be empty.");
    }
    if text == "." || text == ".." {
        return Some("The program can\u{2019}t be . or ..; write an absolute path or a bare name.");
    }
    if text.contains('/') && !text.starts_with('/') {
        return Some(
            "A program with a / is an absolute path and must start with one; a bare name has no /.",
        );
    }
    None
}

fn parameter_reference(members: &[(String, JsonNode)]) -> Option<(&String, &JsonNode)> {
    match members {
        [(key, value)] if key == "param" => match &value.value {
            Json::String(name) => Some((name, value)),
            _ => None,
        },
        _ => None,
    }
}

struct Reader<'a> {
    file: &'a [u8],
    start: usize,
    end: usize,
    pos: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    fn parse(file: &'a [u8], start: usize, end: usize) -> Result<JsonNode, JsonError> {
        let mut reader = Self {
            file,
            start,
            end,
            pos: start,
            depth: 0,
        };
        reader.skip_whitespace();
        let node = reader.parse_value()?;
        reader.skip_whitespace();
        if reader.pos < reader.end {
            return Err(reader.invalid());
        }
        Ok(node)
    }

    fn invalid(&self) -> JsonError {
        JsonError {
            code: DiagnosticCode::ArgvJsonInvalid,
            span: span(self.start, self.end),
        }
    }

    fn byte(&self, pos: usize) -> Option<u8> {
        if pos < self.end {
            self.file.get(pos).copied()
        } else {
            None
        }
    }

    fn skip_whitespace(&mut self) {
        while matches!(
            self.byte(self.pos),
            Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')
        ) {
            self.pos += 1;
        }
    }

    fn expect_literal(&mut self, literal: &[u8]) -> Result<(), JsonError> {
        let end = self.pos + literal.len();
        if end <= self.end && self.file.get(self.pos..end) == Some(literal) {
            self.pos = end;
            Ok(())
        } else {
            Err(self.invalid())
        }
    }

    fn parse_value(&mut self) -> Result<JsonNode, JsonError> {
        let start = self.pos;
        let value = match self.byte(start) {
            Some(b'[') => self.parse_array()?,
            Some(b'{') => self.parse_object()?,
            Some(b'"') => Json::String(self.parse_string()?),
            Some(b't') => {
                self.expect_literal(b"true")?;
                Json::Bool
            }
            Some(b'f') => {
                self.expect_literal(b"false")?;
                Json::Bool
            }
            Some(b'n') => {
                self.expect_literal(b"null")?;
                Json::Null
            }
            Some(b'-') | Some(b'0'..=b'9') => {
                self.parse_number()?;
                Json::Number
            }
            _ => return Err(self.invalid()),
        };
        Ok(JsonNode {
            value,
            start,
            end: self.pos,
        })
    }

    fn enter(&mut self, at: usize) -> Result<(), JsonError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(JsonError {
                code: DiagnosticCode::LimitExceeded,
                span: span(at, at + 1),
            });
        }
        Ok(())
    }

    fn parse_array(&mut self) -> Result<Json, JsonError> {
        self.enter(self.pos)?;
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.byte(self.pos) == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(Json::Array(items));
        }
        loop {
            self.skip_whitespace();
            let item = self.parse_value()?;
            if items.len() >= MAX_ELEMENTS {
                return Err(JsonError {
                    code: DiagnosticCode::LimitExceeded,
                    span: span(item.start, item.end),
                });
            }
            items.push(item);
            self.skip_whitespace();
            match self.byte(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.invalid()),
            }
        }
        self.depth -= 1;
        Ok(Json::Array(items))
    }

    fn parse_object(&mut self) -> Result<Json, JsonError> {
        self.enter(self.pos)?;
        self.pos += 1;
        let mut members: Vec<(String, JsonNode)> = Vec::new();
        self.skip_whitespace();
        if self.byte(self.pos) == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(Json::Object(members));
        }
        loop {
            self.skip_whitespace();
            if self.byte(self.pos) != Some(b'"') {
                return Err(self.invalid());
            }
            let key = self.parse_string()?;
            if members.iter().any(|(existing, _)| *existing == key) {
                return Err(self.invalid());
            }
            self.skip_whitespace();
            if self.byte(self.pos) != Some(b':') {
                return Err(self.invalid());
            }
            self.pos += 1;
            self.skip_whitespace();
            let value = self.parse_value()?;
            members.push((key, value));
            self.skip_whitespace();
            match self.byte(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.invalid()),
            }
        }
        self.depth -= 1;
        Ok(Json::Object(members))
    }

    fn parse_string(&mut self) -> Result<String, JsonError> {
        // At the opening quote.
        self.pos += 1;
        let mut text = String::new();
        loop {
            let Some(byte) = self.byte(self.pos) else {
                return Err(self.invalid());
            };
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Ok(text);
                }
                b'\\' => {
                    let escaped = match self.byte(self.pos + 1) {
                        Some(b'"') => '"',
                        Some(b'\\') => '\\',
                        Some(b'/') => '/',
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
                        Some(b'u') => {
                            let ch = self.parse_unicode_escape()?;
                            text.push(ch);
                            continue;
                        }
                        _ => return Err(self.invalid()),
                    };
                    text.push(escaped);
                    self.pos += 2;
                }
                0x00..=0x1f => return Err(self.invalid()),
                _ => {
                    let len = match byte {
                        0x00..=0x7f => 1,
                        0xc0..=0xdf => 2,
                        0xe0..=0xef => 3,
                        _ => 4,
                    };
                    let bytes = self
                        .file
                        .get(self.pos..self.pos + len)
                        .filter(|_| self.pos + len <= self.end)
                        .ok_or_else(|| self.invalid())?;
                    text.push_str(std::str::from_utf8(bytes).map_err(|_| self.invalid())?);
                    self.pos += len;
                }
            }
        }
    }

    /// A `\u` escape at `self.pos`, with its low surrogate when it's a high one. Advances past
    /// the escape.
    fn parse_unicode_escape(&mut self) -> Result<char, JsonError> {
        let first = self.hex4(self.pos + 2)?;
        self.pos += 6;
        let code = match first {
            0xd800..=0xdbff => {
                if self.byte(self.pos) != Some(b'\\') || self.byte(self.pos + 1) != Some(b'u') {
                    return Err(self.invalid());
                }
                let second = self.hex4(self.pos + 2)?;
                if !(0xdc00..=0xdfff).contains(&second) {
                    return Err(self.invalid());
                }
                self.pos += 6;
                0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
            }
            0xdc00..=0xdfff => return Err(self.invalid()),
            other => other,
        };
        match char::from_u32(code) {
            Some('\0') | None => Err(self.invalid()),
            Some(ch) => Ok(ch),
        }
    }

    fn hex4(&self, at: usize) -> Result<u32, JsonError> {
        let bytes = self
            .file
            .get(at..at + 4)
            .filter(|_| at + 4 <= self.end)
            .ok_or_else(|| self.invalid())?;
        let text = std::str::from_utf8(bytes).map_err(|_| self.invalid())?;
        if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(self.invalid());
        }
        u32::from_str_radix(text, 16).map_err(|_| self.invalid())
    }

    /// `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`
    fn parse_number(&mut self) -> Result<(), JsonError> {
        if self.byte(self.pos) == Some(b'-') {
            self.pos += 1;
        }
        match self.byte(self.pos) {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => self.skip_digits(),
            _ => return Err(self.invalid()),
        }
        if self.byte(self.pos) == Some(b'.') {
            self.pos += 1;
            if !self.byte(self.pos).is_some_and(|b| b.is_ascii_digit()) {
                return Err(self.invalid());
            }
            self.skip_digits();
        }
        if matches!(self.byte(self.pos), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.byte(self.pos), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            if !self.byte(self.pos).is_some_and(|b| b.is_ascii_digit()) {
                return Err(self.invalid());
            }
            self.skip_digits();
        }
        Ok(())
    }

    fn skip_digits(&mut self) {
        while self.byte(self.pos).is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_text(text: &str, declared: &[&str]) -> (Option<Vec<ArgvElement>>, Vec<Diagnostic>) {
        let declared: HashSet<String> = declared.iter().map(|s| (*s).to_owned()).collect();
        check(text.as_bytes(), 0, text.len(), Some(&declared))
    }

    #[test]
    fn reads_literals_references_and_escapes() {
        let (elements, diagnostics) = check_text(
            "[\"printf\", \"a\\u00e9\\ud83d\\ude00\\n\", {\"param\": \"word\"}, \"\", \"{{x}}\"]\n",
            &["word"],
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(
            elements.unwrap(),
            vec![
                ArgvElement::Literal("printf".into()),
                ArgvElement::Literal("a\u{e9}\u{1f600}\n".into()),
                ArgvElement::Param("word".into()),
                ArgvElement::Literal(String::new()),
                ArgvElement::Literal("{{x}}".into()),
            ]
        );
    }

    #[test]
    fn rejects_lenient_json() {
        for text in [
            "[\"a\",]",
            "[\"a\"] x",
            "[\"a\" // c\n]",
            "['a']",
            "[\"a\"",
            "[\"a\\x\"]",
            "[\"a\nb\"]",
            "[\"\\udc00\"]",
            "[\"\\ud800x\"]",
            "[\"\\u0000\"]",
            "[01]",
            "[1.]",
            "[1e]",
            "[.5]",
            "[+1]",
            "{\"a\":1,\"a\":2}",
            "",
            "   ",
            "[\"a\" \"b\"]",
            "[tru]",
        ] {
            let (elements, diagnostics) = check_text(text, &[]);
            assert!(elements.is_none(), "{text:?}");
            assert_eq!(diagnostics.len(), 1, "{text:?}");
            assert_eq!(
                diagnostics[0].code,
                DiagnosticCode::ArgvJsonInvalid,
                "{text:?}"
            );
            assert_eq!(diagnostics[0].span, span(0, text.len()), "{text:?}");
        }
    }

    #[test]
    fn reports_every_shape_problem_with_its_span() {
        let (elements, diagnostics) = check_text(
            "[\"tool\", 5, {\"param\": \"a\"}, {\"param\": 1}, {\"secret\": \"x\"}, null, {\"param\": \"b\"}]",
            &["b"],
        );
        assert!(elements.is_none());
        let codes: Vec<(DiagnosticCode, u64, u64)> = diagnostics
            .iter()
            .map(|d| (d.code, d.span.start, d.span.end))
            .collect();
        assert_eq!(
            codes,
            vec![
                (DiagnosticCode::ArgvShapeInvalid, 9, 10),
                (DiagnosticCode::ArgvParamUndeclared, 22, 25),
                (DiagnosticCode::ArgvShapeInvalid, 28, 40),
                (DiagnosticCode::ArgvShapeInvalid, 42, 57),
                (DiagnosticCode::ArgvShapeInvalid, 59, 63),
            ]
        );
    }

    #[test]
    fn checks_the_program() {
        for (text, expected) in [
            ("[\"\"]", Some(DiagnosticCode::ArgvProgramInvalid)),
            ("[\".\"]", Some(DiagnosticCode::ArgvProgramInvalid)),
            ("[\"..\"]", Some(DiagnosticCode::ArgvProgramInvalid)),
            ("[\"bin/tool\"]", Some(DiagnosticCode::ArgvProgramInvalid)),
            ("[\"./tool\"]", Some(DiagnosticCode::ArgvProgramInvalid)),
            (
                "[{\"param\": \"a\"}]",
                Some(DiagnosticCode::ArgvProgramInvalid),
            ),
            ("[true]", Some(DiagnosticCode::ArgvProgramInvalid)),
            ("[]", Some(DiagnosticCode::ArgvShapeInvalid)),
            ("\"tool\"", Some(DiagnosticCode::ArgvShapeInvalid)),
            ("[\"/usr/bin/tool\"]", None),
            ("[\"tool\"]", None),
            ("[\"...\"]", None),
        ] {
            let (_, diagnostics) = check_text(text, &["a"]);
            assert_eq!(diagnostics.first().map(|d| d.code), expected, "{text:?}");
        }
    }

    #[test]
    fn references_are_not_checked_without_a_parameter_list() {
        let (elements, diagnostics) = check("[\"t\", {\"param\": \"x\"}]".as_bytes(), 0, 21, None);
        assert!(diagnostics.is_empty());
        assert_eq!(elements.unwrap().len(), 2);
    }

    #[test]
    fn enforces_depth_and_element_limits() {
        let deep = "[\"t\", [[[[[[[[1]]]]]]]]]";
        let (_, diagnostics) = check_text(deep, &[]);
        assert_eq!(diagnostics[0].code, DiagnosticCode::LimitExceeded);
        assert_eq!(diagnostics[0].span, span(13, 14));
        let at_limit = "[\"t\", [[[[[[[1]]]]]]]]";
        let (_, diagnostics) = check_text(at_limit, &[]);
        assert_eq!(diagnostics[0].code, DiagnosticCode::ArgvShapeInvalid);
        let mut many = String::from("[\"t\"");
        for _ in 0..MAX_ELEMENTS {
            many.push_str(", \"x\"");
        }
        many.push(']');
        let (_, diagnostics) = check_text(&many, &[]);
        assert_eq!(diagnostics[0].code, DiagnosticCode::LimitExceeded);
        assert_eq!(diagnostics[0].span, span(many.len() - 4, many.len() - 1));
        let mut fits = String::from("[\"t\"");
        for _ in 1..MAX_ELEMENTS {
            fits.push_str(", \"x\"");
        }
        fits.push(']');
        let (elements, diagnostics) = check_text(&fits, &[]);
        assert!(diagnostics.is_empty());
        assert_eq!(elements.unwrap().len(), MAX_ELEMENTS);
    }
}
