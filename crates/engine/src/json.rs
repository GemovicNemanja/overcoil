//! The strict JSON reading `spec/results/` asks of a result file, an artifact an assertion reads
//! and an `example.json`: RFC 8259 text holding one value, no duplicate member name at any
//! depth, no unpaired surrogate escape, with the depth and number rules checked on the tree.
//!
//! The parser is iterative and never builds a container deeper than the limit it is given, so
//! a document nested past any bound neither exhausts the stack nor builds a tree that would.
//! Member order is kept as written, because diagnostics follow it.

use std::collections::HashSet;

/// Every integer a document may hold lies within plus or minus this value.
pub const MAX_INTEGER: i64 = 9_007_199_254_740_991;

/// A parsed value, with members in the order the text writes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Null,
    Bool(bool),
    /// A number: its value when it is an integer within [`MAX_INTEGER`], none when it has a
    /// fraction or an exponent, or lies outside that range.
    Number(Option<i64>),
    String(String),
    Array(Vec<Node>),
    Object(Vec<(String, Node)>),
    /// A container that opened one level past the depth limit. Nothing inside it was kept.
    TooDeep,
}

/// The text is not one RFC 8259 JSON value within the rules above.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invalid;

enum Frame {
    Array {
        items: Vec<Node>,
        depth: usize,
    },
    Object {
        members: Vec<(String, Node)>,
        keys: HashSet<String>,
        key: Option<String>,
        depth: usize,
    },
}

impl Frame {
    fn depth(&self) -> usize {
        match self {
            Self::Array { depth, .. } | Self::Object { depth, .. } => *depth,
        }
    }
}

/// Parses `text` as one JSON value. A container at depth `max_depth + 1` is kept as
/// [`Node::TooDeep`], counting a top-level container as depth one; anything deeper is checked
/// for syntax and duplicates and then dropped.
pub fn parse(text: &str, max_depth: usize) -> Result<Node, Invalid> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        text,
        at: 0,
    };
    let mut stack: Vec<Frame> = Vec::new();
    'value: loop {
        parser.skip_whitespace();
        let depth = stack.len() + 1;
        let mut done: Option<Node> = match parser.peek().ok_or(Invalid)? {
            b'{' => {
                parser.at += 1;
                parser.skip_whitespace();
                if parser.eat(b'}') {
                    Some(Node::Object(Vec::new()))
                } else {
                    let key = parser.key()?;
                    let mut keys = HashSet::new();
                    keys.insert(key.clone());
                    stack.push(Frame::Object {
                        members: Vec::new(),
                        keys,
                        key: Some(key),
                        depth,
                    });
                    continue 'value;
                }
            }
            b'[' => {
                parser.at += 1;
                parser.skip_whitespace();
                if parser.eat(b']') {
                    Some(Node::Array(Vec::new()))
                } else {
                    stack.push(Frame::Array {
                        items: Vec::new(),
                        depth,
                    });
                    continue 'value;
                }
            }
            b'"' => Some(Node::String(parser.string()?)),
            b't' => parser.literal("true", Node::Bool(true))?,
            b'f' => parser.literal("false", Node::Bool(false))?,
            b'n' => parser.literal("null", Node::Null)?,
            b'-' | b'0'..=b'9' => Some(Node::Number(parser.number()?)),
            _ => return Err(Invalid),
        };
        // An empty container at a depth past the limit is still a container there.
        if let Some(Node::Array(_) | Node::Object(_)) = done
            && depth > max_depth
        {
            done = (depth == max_depth + 1).then_some(Node::TooDeep);
        }
        // Hands the completed value to its container, closing every container it completes.
        loop {
            let Some(frame) = stack.last_mut() else {
                parser.skip_whitespace();
                return match (parser.peek(), done) {
                    (None, Some(node)) => Ok(node),
                    _ => Err(Invalid),
                };
            };
            let keep = frame.depth() <= max_depth;
            parser.skip_whitespace();
            match frame {
                Frame::Array { items, .. } => {
                    if keep && let Some(node) = done.take() {
                        items.push(node);
                    }
                    if parser.eat(b',') {
                        continue 'value;
                    }
                    if !parser.eat(b']') {
                        return Err(Invalid);
                    }
                }
                Frame::Object {
                    members, keys, key, ..
                } => {
                    let name = key.take().ok_or(Invalid)?;
                    if keep && let Some(node) = done.take() {
                        members.push((name, node));
                    }
                    if parser.eat(b',') {
                        parser.skip_whitespace();
                        let next = parser.key()?;
                        if !keys.insert(next.clone()) {
                            return Err(Invalid);
                        }
                        *key = Some(next);
                        continue 'value;
                    }
                    if !parser.eat(b'}') {
                        return Err(Invalid);
                    }
                }
            }
            let Some(closed) = stack.pop() else {
                return Err(Invalid);
            };
            let depth = closed.depth();
            done = if depth <= max_depth {
                Some(match closed {
                    Frame::Array { items, .. } => Node::Array(items),
                    Frame::Object { members, .. } => Node::Object(members),
                })
            } else if depth == max_depth + 1 {
                Some(Node::TooDeep)
            } else {
                None
            };
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    text: &'a str,
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    /// A member name and the colon after it.
    fn key(&mut self) -> Result<String, Invalid> {
        if self.peek() != Some(b'"') {
            return Err(Invalid);
        }
        let key = self.string()?;
        self.skip_whitespace();
        if !self.eat(b':') {
            return Err(Invalid);
        }
        Ok(key)
    }

    fn literal(&mut self, word: &str, node: Node) -> Result<Option<Node>, Invalid> {
        if self.bytes.get(self.at..self.at + word.len()) == Some(word.as_bytes()) {
            self.at += word.len();
            Ok(Some(node))
        } else {
            Err(Invalid)
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        self.at - start
    }

    /// `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`, as an integer when it is one.
    fn number(&mut self) -> Result<Option<i64>, Invalid> {
        let start = self.at;
        self.eat(b'-');
        match self.peek() {
            Some(b'0') => self.at += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(Invalid),
        }
        let mut integer = true;
        if self.eat(b'.') {
            integer = false;
            if self.digits() == 0 {
                return Err(Invalid);
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            integer = false;
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if self.digits() == 0 {
                return Err(Invalid);
            }
        }
        let lexeme = self.text.get(start..self.at).ok_or(Invalid)?;
        Ok(integer
            .then(|| lexeme.parse::<i64>().ok())
            .flatten()
            .filter(|value| value.unsigned_abs() <= MAX_INTEGER.unsigned_abs()))
    }

    fn hex4(&mut self) -> Result<u32, Invalid> {
        let digits = self.text.get(self.at..self.at + 4).ok_or(Invalid)?;
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Invalid);
        }
        self.at += 4;
        u32::from_str_radix(digits, 16).map_err(|_| Invalid)
    }

    fn string(&mut self) -> Result<String, Invalid> {
        // The opening quote.
        self.at += 1;
        let mut out = String::new();
        loop {
            let start = self.at;
            while let Some(byte) = self.peek() {
                if byte == b'"' || byte == b'\\' || byte < 0x20 {
                    break;
                }
                self.at += 1;
            }
            // Every stop is at an ASCII byte, so the run ends on a character boundary.
            out.push_str(self.text.get(start..self.at).ok_or(Invalid)?);
            match self.peek() {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.at += 1;
                    let escape = self.peek().ok_or(Invalid)?;
                    self.at += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let unit = self.hex4()?;
                            let scalar = match unit {
                                0xD800..=0xDBFF => {
                                    if !(self.eat(b'\\') && self.eat(b'u')) {
                                        return Err(Invalid);
                                    }
                                    let low = self.hex4()?;
                                    if !(0xDC00..=0xDFFF).contains(&low) {
                                        return Err(Invalid);
                                    }
                                    0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00)
                                }
                                0xDC00..=0xDFFF => return Err(Invalid),
                                _ => unit,
                            };
                            out.push(char::from_u32(scalar).ok_or(Invalid)?);
                        }
                        _ => return Err(Invalid),
                    }
                }
                // A raw control character, or the end of the text.
                _ => return Err(Invalid),
            }
        }
    }
}

/// An RFC 6901 reference token for `name`.
pub fn escape_token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// The JSON Pointer of `name` below `parent`.
pub fn child(parent: &str, name: &str) -> String {
    format!("{parent}/{}", escape_token(name))
}

/// The pointer of every number below `node` that is not an integer within [`MAX_INTEGER`], in
/// document order. A [`Node::TooDeep`] container is not looked into.
pub fn unsupported_numbers(node: &Node, at: &str, found: &mut Vec<String>) {
    match node {
        Node::Number(None) => found.push(at.to_owned()),
        Node::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                unsupported_numbers(item, &child(at, &index.to_string()), found);
            }
        }
        Node::Object(members) => {
            for (name, value) in members {
                unsupported_numbers(value, &child(at, name), found);
            }
        }
        _ => {}
    }
}

/// Whether a container past the depth limit lies anywhere below `node`.
pub fn too_deep(node: &Node) -> bool {
    match node {
        Node::TooDeep => true,
        Node::Array(items) => items.iter().any(too_deep),
        Node::Object(members) => members.iter().any(|(_, value)| too_deep(value)),
        _ => false,
    }
}

/// The node as a `serde_json` value. A [`Node::TooDeep`] container becomes null; callers convert
/// only a tree that passed the depth rule. A number that is not a supported integer becomes null
/// for the same reason.
pub fn to_value(node: &Node) -> serde_json::Value {
    use serde_json::Value;
    match node {
        Node::Null | Node::TooDeep | Node::Number(None) => Value::Null,
        Node::Bool(value) => Value::Bool(*value),
        Node::Number(Some(value)) => Value::from(*value),
        Node::String(value) => Value::String(value.clone()),
        Node::Array(items) => Value::Array(items.iter().map(to_value).collect()),
        Node::Object(members) => Value::Object(
            members
                .iter()
                .map(|(name, value)| (name.clone(), to_value(value)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> Node {
        parse(text, 64).unwrap()
    }

    #[test]
    fn reads_every_kind_of_value_in_member_order() {
        assert_eq!(
            ok(
                r#" {"b": [true, false, null], "a": "x\"\\\/\b\f\n\r\t\u00e9\ud83d\ude00", "n": -0} "#
            ),
            Node::Object(vec![
                (
                    "b".to_owned(),
                    Node::Array(vec![Node::Bool(true), Node::Bool(false), Node::Null])
                ),
                (
                    "a".to_owned(),
                    Node::String("x\"\\/\u{8}\u{c}\n\r\t\u{e9}\u{1f600}".to_owned())
                ),
                ("n".to_owned(), Node::Number(Some(0))),
            ])
        );
        assert_eq!(ok("[]"), Node::Array(Vec::new()));
        assert_eq!(ok("{}"), Node::Object(Vec::new()));
        assert_eq!(ok("\"\\u0000\""), Node::String("\0".to_owned()));
    }

    #[test]
    fn refuses_what_rfc_8259_and_the_rules_refuse() {
        for text in [
            "",
            " ",
            "{",
            "[1,]",
            "{\"a\":1,}",
            "{\"a\" 1}",
            "{a:1}",
            "01",
            "1.",
            ".5",
            "1e",
            "+1",
            "tru",
            "nulls",
            "\"a",
            "\"\t\"",
            "\"\\x\"",
            "\"\\u12\"",
            "\"\\ud800\"",
            "\"\\udc00\"",
            "\"\\ud800\\u0041\"",
            "{\"a\":1,\"a\":2}",
            "{\"a\":{\"b\":1,\"b\":2}}",
            "[1] [2]",
            "'a'",
        ] {
            assert_eq!(parse(text, 64), Err(Invalid), "{text:?}");
        }
    }

    #[test]
    fn numbers_keep_only_supported_integers() {
        assert_eq!(ok("9007199254740991"), Node::Number(Some(MAX_INTEGER)));
        assert_eq!(ok("-9007199254740991"), Node::Number(Some(-MAX_INTEGER)));
        for text in [
            "9007199254740992",
            "-9007199254740992",
            "1.0",
            "1e2",
            "1E-2",
            "123456789012345678901234567890",
        ] {
            assert_eq!(ok(text), Node::Number(None), "{text}");
        }
    }

    #[test]
    fn depth_is_bounded_without_building_the_deep_part() {
        assert!(!too_deep(&parse("[[[]]]", 3).unwrap()));
        assert_eq!(
            parse("[[[[1]]]]", 3).unwrap(),
            Node::Array(vec![Node::Array(vec![Node::Array(vec![Node::TooDeep])])])
        );
        assert_eq!(
            parse("[[[{}]]]", 3).unwrap(),
            Node::Array(vec![Node::Array(vec![Node::Array(vec![Node::TooDeep])])])
        );
        // Far past any stack a recursive reader would have, and still checked for syntax.
        let deep = format!("{}{}", "[".repeat(500_000), "]".repeat(500_000));
        assert!(too_deep(&parse(&deep, 64).unwrap()));
        let unclosed = "[".repeat(500_000);
        assert_eq!(parse(&unclosed, 64), Err(Invalid));
        let duplicate_deep = format!("{}{{\"a\":1,\"a\":2}}{}", "[".repeat(100), "]".repeat(100));
        assert_eq!(parse(&duplicate_deep, 64), Err(Invalid));
    }

    #[test]
    fn pointers_escape_their_tokens_and_numbers_are_found_in_order() {
        let node = ok(r#"{"a/b": [1, 1.5], "c~d": {"e": 1e2}}"#);
        let mut found = Vec::new();
        unsupported_numbers(&node, "", &mut found);
        assert_eq!(found, ["/a~1b/1", "/c~0d/e"]);
    }
}
