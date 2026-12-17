//! The parameter pattern syntax: `spec/format/parameters.md`.
//!
//! A pattern is a small regular expression with no feature that needs backtracking, so a match
//! runs in time linear in the value's length. The syntax is parsed here into an abstract tree,
//! checked against the contract's limits, and compiled to a non-deterministic automaton that a
//! breadth-first simulation runs without ever revisiting a state within one step.

/// Groups may nest this deep.
pub(crate) const MAX_GROUP_DEPTH: usize = 16;

/// The largest count in a counted repetition, and the largest repetition weight.
pub(crate) const MAX_REPETITION: u32 = 1000;

/// A compiled pattern that matches whole values.
#[derive(Debug, Clone)]
pub struct Pattern {
    program: Vec<Inst>,
    classes: Vec<Class>,
}

/// Why a pattern is invalid, for the diagnostic's message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone)]
enum Ast {
    Empty,
    Char(char),
    Any,
    Class(Class),
    Concat(Vec<Ast>),
    Alt(Vec<Ast>),
    Repeat {
        inner: Box<Ast>,
        min: u32,
        max: Option<u32>,
    },
}

#[derive(Debug, Clone)]
struct Class {
    negated: bool,
    items: Vec<ClassItem>,
}

#[derive(Debug, Clone, Copy)]
enum ClassItem {
    Range(char, char),
    Digit(bool),
    Word(bool),
    Space(bool),
}

#[derive(Debug, Clone)]
enum Inst {
    Char(char),
    Any,
    Class(usize),
    Split(usize, usize),
    Jump(usize),
    Match,
}

/// Compiles a pattern, or says why it isn't one.
pub(crate) fn compile(pattern: &str) -> Result<Pattern, Error> {
    let ast = Parser::parse(pattern)?;
    check_weight(&ast, 1)?;
    let mut compiler = Compiler {
        program: Vec::new(),
        classes: Vec::new(),
    };
    compiler.emit(&ast);
    compiler.program.push(Inst::Match);
    Ok(Pattern {
        program: compiler.program,
        classes: compiler.classes,
    })
}

impl Pattern {
    /// Compiles a pattern, or says why it isn't one. Binding uses it to apply a declaration's
    /// `pattern` to a supplied value with the same engine that validated the declaration.
    pub fn compile(pattern: &str) -> Result<Self, Error> {
        compile(pattern)
    }

    /// Whether the pattern matches the whole value.
    pub fn matches(&self, value: &str) -> bool {
        let mut current: Vec<usize> = Vec::new();
        let mut next: Vec<usize> = Vec::new();
        let mut visited = vec![usize::MAX; self.program.len()];
        let mut step = 0;
        self.add_state(&mut current, &mut visited, step, 0);
        for ch in value.chars() {
            step += 1;
            next.clear();
            for &pc in &current {
                let advances = match self.program.get(pc) {
                    Some(Inst::Char(c)) => *c == ch,
                    Some(Inst::Any) => ch != '\n',
                    Some(Inst::Class(index)) => self
                        .classes
                        .get(*index)
                        .is_some_and(|class| class.matches(ch)),
                    _ => false,
                };
                if advances {
                    self.add_state(&mut next, &mut visited, step, pc + 1);
                }
            }
            std::mem::swap(&mut current, &mut next);
            if current.is_empty() {
                return false;
            }
        }
        current
            .iter()
            .any(|&pc| matches!(self.program.get(pc), Some(Inst::Match)))
    }

    /// Adds `pc` and everything reachable from it without consuming a character.
    fn add_state(&self, list: &mut Vec<usize>, visited: &mut [usize], step: usize, pc: usize) {
        let mut stack = vec![pc];
        while let Some(pc) = stack.pop() {
            if visited.get(pc).copied() == Some(step) {
                continue;
            }
            if let Some(slot) = visited.get_mut(pc) {
                *slot = step;
            }
            match self.program.get(pc) {
                Some(Inst::Jump(target)) => stack.push(*target),
                Some(Inst::Split(first, second)) => {
                    stack.push(*second);
                    stack.push(*first);
                }
                Some(_) => list.push(pc),
                None => {}
            }
        }
    }
}

impl Class {
    fn matches(&self, ch: char) -> bool {
        let any = self.items.iter().any(|item| item.matches(ch));
        any != self.negated
    }
}

impl ClassItem {
    fn matches(self, ch: char) -> bool {
        match self {
            Self::Range(low, high) => low <= ch && ch <= high,
            Self::Digit(negated) => ch.is_ascii_digit() != negated,
            Self::Word(negated) => (ch.is_ascii_alphanumeric() || ch == '_') != negated,
            Self::Space(negated) => {
                matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}' | '\u{b}') != negated
            }
        }
    }
}

const METACHARACTERS: &[char] = &[
    '.', '+', '*', '?', '(', ')', '|', '[', ']', '{', '}', '^', '$', '\\',
];

struct Parser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn parse(pattern: &str) -> Result<Ast, Error> {
        let mut chars: Vec<char> = pattern.chars().collect();
        let mut start = 0;
        if chars.first() == Some(&'^') {
            start = 1;
        }
        // A trailing `$` is an anchor only when an even number of backslashes precedes it.
        if chars.last() == Some(&'$') && chars.len() > start {
            let backslashes = chars[..chars.len() - 1]
                .iter()
                .rev()
                .take_while(|&&c| c == '\\')
                .count();
            if backslashes % 2 == 0 {
                chars.pop();
            }
        }
        let mut parser = Self {
            chars,
            pos: start,
            depth: 0,
        };
        let ast = parser.parse_alternation()?;
        if parser.pos < parser.chars.len() {
            return Err(Error("a closing parenthesis has no opening one".to_owned()));
        }
        Ok(ast)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn parse_alternation(&mut self) -> Result<Ast, Error> {
        let mut alternatives = vec![self.parse_concatenation()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            alternatives.push(self.parse_concatenation()?);
        }
        Ok(if alternatives.len() == 1 {
            alternatives.remove(0)
        } else {
            Ast::Alt(alternatives)
        })
    }

    fn parse_concatenation(&mut self) -> Result<Ast, Error> {
        let mut items = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' || ch == ')' {
                break;
            }
            items.push(self.parse_repetition()?);
        }
        Ok(match items.len() {
            0 => Ast::Empty,
            1 => items.remove(0),
            _ => Ast::Concat(items),
        })
    }

    fn parse_repetition(&mut self) -> Result<Ast, Error> {
        let atom = self.parse_atom()?;
        let Some((min, max)) = self.parse_quantifier()? else {
            return Ok(atom);
        };
        if matches!(self.peek(), Some('*') | Some('+') | Some('?') | Some('{')) {
            return Err(Error("two quantifiers in a row".to_owned()));
        }
        Ok(Ast::Repeat {
            inner: Box::new(atom),
            min,
            max,
        })
    }

    fn parse_quantifier(&mut self) -> Result<Option<(u32, Option<u32>)>, Error> {
        match self.peek() {
            Some('*') => {
                self.pos += 1;
                Ok(Some((0, None)))
            }
            Some('+') => {
                self.pos += 1;
                Ok(Some((1, None)))
            }
            Some('?') => {
                self.pos += 1;
                Ok(Some((0, Some(1))))
            }
            Some('{') => {
                self.pos += 1;
                let min = self.parse_count()?;
                let max = match self.peek() {
                    Some('}') => Some(min),
                    Some(',') => {
                        self.pos += 1;
                        if self.peek() == Some('}') {
                            None
                        } else {
                            Some(self.parse_count()?)
                        }
                    }
                    _ => return Err(Error("an unescaped brace outside a quantifier".to_owned())),
                };
                if self.peek() != Some('}') {
                    return Err(Error("an unescaped brace outside a quantifier".to_owned()));
                }
                self.pos += 1;
                if let Some(max) = max
                    && max < min
                {
                    return Err(Error(
                        "a counted repetition whose maximum is below its minimum".to_owned(),
                    ));
                }
                Ok(Some((min, max)))
            }
            _ => Ok(None),
        }
    }

    fn parse_count(&mut self) -> Result<u32, Error> {
        let start = self.pos;
        let mut value: u32 = 0;
        while let Some(digit) = self.peek().and_then(|c| c.to_digit(10)) {
            value = value.saturating_mul(10).saturating_add(digit);
            self.pos += 1;
        }
        if self.pos == start {
            return Err(Error("an unescaped brace outside a quantifier".to_owned()));
        }
        if value > MAX_REPETITION {
            return Err(Error(format!("a repetition count above {MAX_REPETITION}")));
        }
        Ok(value)
    }

    fn parse_atom(&mut self) -> Result<Ast, Error> {
        let Some(ch) = self.peek() else {
            return Err(Error("a quantifier with nothing to repeat".to_owned()));
        };
        self.pos += 1;
        match ch {
            '(' => {
                if self.peek() == Some('?') {
                    if self.peek_at(1) == Some(':') {
                        self.pos += 2;
                    } else {
                        return Err(Error(
                            "lookaround, named groups and inline flags aren\u{2019}t supported"
                                .to_owned(),
                        ));
                    }
                }
                self.depth += 1;
                if self.depth > MAX_GROUP_DEPTH {
                    return Err(Error(format!(
                        "groups nested more than {MAX_GROUP_DEPTH} deep"
                    )));
                }
                let inner = self.parse_alternation()?;
                if self.peek() != Some(')') {
                    return Err(Error(
                        "an opening parenthesis has no closing one".to_owned(),
                    ));
                }
                self.pos += 1;
                self.depth -= 1;
                Ok(inner)
            }
            '[' => self.parse_class(),
            '.' => Ok(Ast::Any),
            '\\' => self.parse_escape(),
            '^' | '$' => Err(Error(
                "an anchor away from the pattern\u{2019}s start or end".to_owned(),
            )),
            '*' | '+' | '?' => Err(Error("a quantifier with nothing to repeat".to_owned())),
            '{' | '}' => Err(Error("an unescaped brace outside a quantifier".to_owned())),
            ']' => Ok(Ast::Char(']')),
            other => Ok(Ast::Char(other)),
        }
    }

    /// The escape after a backslash, inside or outside a class.
    fn parse_escape(&mut self) -> Result<Ast, Error> {
        let Some(ch) = self.peek() else {
            return Err(Error("a backslash with nothing after it".to_owned()));
        };
        self.pos += 1;
        let item = match ch {
            'n' => return Ok(Ast::Char('\n')),
            'r' => return Ok(Ast::Char('\r')),
            't' => return Ok(Ast::Char('\t')),
            'd' => ClassItem::Digit(false),
            'D' => ClassItem::Digit(true),
            'w' => ClassItem::Word(false),
            'W' => ClassItem::Word(true),
            's' => ClassItem::Space(false),
            'S' => ClassItem::Space(true),
            '-' => return Ok(Ast::Char('-')),
            other if METACHARACTERS.contains(&other) => return Ok(Ast::Char(other)),
            _ => return Err(Error("an unsupported backslash escape".to_owned())),
        };
        Ok(Ast::Class(Class {
            negated: false,
            items: vec![item],
        }))
    }

    fn parse_class(&mut self) -> Result<Ast, Error> {
        let negated = self.peek() == Some('^');
        if negated {
            self.pos += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let Some(ch) = self.peek() else {
                return Err(Error("a character class has no closing bracket".to_owned()));
            };
            if ch == ']' {
                self.pos += 1;
                break;
            }
            self.pos += 1;
            let single = match ch {
                '[' => {
                    return Err(Error(
                        "an unescaped bracket inside a character class".to_owned(),
                    ));
                }
                '\\' => match self.parse_escape()? {
                    Ast::Char(c) => Some(c),
                    Ast::Class(class) => {
                        items.extend(class.items);
                        if self.peek() == Some('-') && self.peek_at(1) != Some(']') {
                            return Err(Error("a range whose end is a class escape".to_owned()));
                        }
                        None
                    }
                    _ => None,
                },
                '-' if first || self.peek() == Some(']') => Some('-'),
                '-' => {
                    return Err(Error(
                        "a hyphen that is neither first, last nor escaped".to_owned(),
                    ));
                }
                other => Some(other),
            };
            first = false;
            let Some(low) = single else {
                continue;
            };
            if self.peek() == Some('-') && self.peek_at(1).is_some_and(|c| c != ']') {
                self.pos += 1;
                let Some(high_char) = self.peek() else {
                    return Err(Error("a character class has no closing bracket".to_owned()));
                };
                self.pos += 1;
                let high = match high_char {
                    '\\' => match self.parse_escape()? {
                        Ast::Char(c) => c,
                        _ => return Err(Error("a range whose end is a class escape".to_owned())),
                    },
                    '[' => {
                        return Err(Error(
                            "an unescaped bracket inside a character class".to_owned(),
                        ));
                    }
                    other => other,
                };
                if high < low {
                    return Err(Error("a range whose end is below its start".to_owned()));
                }
                items.push(ClassItem::Range(low, high));
            } else {
                items.push(ClassItem::Range(low, low));
            }
        }
        if items.is_empty() {
            return Err(Error("an empty character class".to_owned()));
        }
        Ok(Ast::Class(Class { negated, items }))
    }
}

/// An atom's weight is the product of the largest finite count of every counted quantifier on
/// it or on a group containing it, and may not exceed the limit.
fn check_weight(ast: &Ast, factor: u32) -> Result<(), Error> {
    match ast {
        Ast::Empty | Ast::Char(_) | Ast::Any | Ast::Class(_) => Ok(()),
        Ast::Concat(items) | Ast::Alt(items) => {
            items.iter().try_for_each(|item| check_weight(item, factor))
        }
        Ast::Repeat { inner, min, max } => {
            let count = max.unwrap_or(*min);
            let counted = max.is_some() || *min > 1;
            let factor = if counted {
                factor.saturating_mul(count)
            } else {
                factor
            };
            if factor > MAX_REPETITION {
                return Err(Error(format!("a repetition weight above {MAX_REPETITION}")));
            }
            check_weight(inner, factor)
        }
    }
}

struct Compiler {
    program: Vec<Inst>,
    classes: Vec<Class>,
}

impl Compiler {
    fn emit(&mut self, ast: &Ast) {
        match ast {
            Ast::Empty => {}
            Ast::Char(c) => self.program.push(Inst::Char(*c)),
            Ast::Any => self.program.push(Inst::Any),
            Ast::Class(class) => {
                self.classes.push(class.clone());
                self.program.push(Inst::Class(self.classes.len() - 1));
            }
            Ast::Concat(items) => items.iter().for_each(|item| self.emit(item)),
            Ast::Alt(alternatives) => {
                let mut jumps = Vec::new();
                for (index, alternative) in alternatives.iter().enumerate() {
                    if index + 1 < alternatives.len() {
                        let split = self.program.len();
                        self.program.push(Inst::Split(split + 1, 0));
                        self.emit(alternative);
                        jumps.push(self.program.len());
                        self.program.push(Inst::Jump(0));
                        let next = self.program.len();
                        if let Some(Inst::Split(_, second)) = self.program.get_mut(split) {
                            *second = next;
                        }
                    } else {
                        self.emit(alternative);
                    }
                }
                let end = self.program.len();
                for jump in jumps {
                    if let Some(Inst::Jump(target)) = self.program.get_mut(jump) {
                        *target = end;
                    }
                }
            }
            Ast::Repeat { inner, min, max } => {
                for _ in 0..*min {
                    self.emit(inner);
                }
                match max {
                    None => {
                        let split = self.program.len();
                        self.program.push(Inst::Split(split + 1, 0));
                        self.emit(inner);
                        self.program.push(Inst::Jump(split));
                        let exit = self.program.len();
                        if let Some(Inst::Split(_, second)) = self.program.get_mut(split) {
                            *second = exit;
                        }
                    }
                    Some(max) => {
                        let mut splits = Vec::new();
                        for _ in *min..*max {
                            let split = self.program.len();
                            self.program.push(Inst::Split(split + 1, 0));
                            splits.push(split);
                            self.emit(inner);
                        }
                        let exit = self.program.len();
                        for split in splits {
                            if let Some(Inst::Split(_, second)) = self.program.get_mut(split) {
                                *second = exit;
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, value: &str) -> bool {
        compile(pattern).unwrap().matches(value)
    }

    #[test]
    fn matches_whole_values_only() {
        assert!(matches("abc", "abc"));
        assert!(!matches("abc", "xabc"));
        assert!(!matches("abc", "abcx"));
        assert!(matches("^abc$", "abc"));
        assert!(matches("", ""));
        assert!(matches("a|", ""));
    }

    #[test]
    fn supports_the_documented_constructs() {
        assert!(matches(
            r"[A-Za-z_][\w.-]{0,31}(?:@[a-z]+|\.(txt|md))?",
            "report.md"
        ));
        assert!(matches(r"\d+\.\d+", "1.25"));
        assert!(!matches(r"\d+\.\d+", "1x25"));
        assert!(matches(r"[^a-c]+", "xyz"));
        assert!(!matches(r"[^a-c]+", "xbz"));
        assert!(matches(r".+", "no newline"));
        assert!(!matches(r".+", "a\nb"));
        assert!(matches(r"\S+\s\S+", "a\tb"));
        assert!(matches(r"a{2,3}", "aaa"));
        assert!(!matches(r"a{2,3}", "aaaa"));
        assert!(matches(r"a{2,}", "aaaaaa"));
        assert!(matches(r"(ab)*c", "ababc"));
        assert!(matches(r"[-a]+", "-a-"));
        assert!(matches(r"[a-]+", "-a-"));
        assert!(matches(r"[\]\[\\]", "\\"));
        assert!(matches(r"\$\^", "$^"));
        assert!(matches("x\\$", "x$"));
        assert!(matches("x\\\\$", "x\\"));
        assert!(matches(r"é+", "ééé"));
        assert!(matches(r"[а-я]+", "привет"));
        assert!(matches(r"(a?){10}", "aaa"));
        assert!(matches(r"(a*)*b", "aaab"));
    }

    #[test]
    fn rejects_what_the_syntax_excludes() {
        for pattern in [
            r"(a",
            r"a)",
            r"a**",
            r"a*?",
            r"a++",
            r"a{2}{3}",
            r"*a",
            r"a{",
            r"a}",
            r"a{,3}",
            r"a{3,2}",
            r"a{1001}",
            r"(a{10}){101}",
            r"\1(a)",
            r"(?=a)",
            r"(?!a)",
            r"(?<n>a)",
            r"(?i)a",
            r"\p{L}",
            r"\bword",
            r"[]",
            r"[^]",
            r"[z-a]",
            r"[a-\d]",
            r"[[a]",
            r"[a\]",
            r"\q",
            r"\/",
            r"a^b",
            r"a$b",
            r"(^a)",
            r"[a-z-0]",
            r"a\",
            r"|*",
            r"(((((((((((((((((a)))))))))))))))))",
        ] {
            assert!(compile(pattern).is_err(), "{pattern:?} compiled");
        }
        compile(r"((((((((((((((((a))))))))))))))))").unwrap();
        compile(r"(a{10}){100}").unwrap();
        compile(r"a{1000}").unwrap();
        compile(r"(a{1000})*").unwrap();
    }

    #[test]
    fn a_dollar_inside_a_class_at_the_end_is_literal() {
        assert!(matches(r"a[$]", "a$"));
        assert!(matches(r"a[b$]", "a$"));
    }
}
