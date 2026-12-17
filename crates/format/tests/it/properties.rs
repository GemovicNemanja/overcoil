//! Property tests for the parser, the serializer, the digest and the edits: whitespace, empty
//! values, Unicode, newlines, option-like values, NUL rejection, duplicate keys, ambiguous YAML,
//! size bounds and forbidden sensitive defaults over inputs a seeded generator varies; then, over
//! random frontmatters, that a serialized file parses back to the same structure and serializes
//! the same way again, that the digest ignores what the contract excludes and follows what it
//! covers, that the parameter-schema digest follows the declarations and nothing else, that a
//! revision taken in pieces is the revision of the whole, and that an edit changes one member or
//! the Run source and no other byte.
//!
//! The generator is a small xorshift so the runs are deterministic, offline and fast, and a
//! failure names the seed and the input that produced it. Every parser input is a variant of the
//! base fixture, which stays the one source of a valid file.

use overcoil_fixtures::Manifest;
use overcoil_format::schedule::{Missed, Overlap, ScheduleEntry, Timing, Weekday};
use overcoil_format::{
    ArgvElement, Button, CanonicalForm, Cwd, DiagnosticCode, EnvValue, Frontmatter, MAX_FILE_SIZE,
    Parameter, Parsed, PathKind, RevisionHasher, Risk, RunSetting, Runner, SecretReference,
    Severity, TextCursor, executable_digest, file_too_large, full_file_revision, parse,
    remove_member, run_section, schema_digest, serialize, set_member, set_run_source,
};
use serde_json::{Value, json};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % (n as u64)) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    fn chance(&mut self, out_of: usize) -> bool {
        self.below(out_of) == 0
    }
}

/// The base fixture as text. Clippy doesn't count a top-level helper of an integration test as
/// test code, so the unwraps are allowed here explicitly.
#[expect(
    clippy::unwrap_used,
    reason = "a missing or non-UTF-8 fixture fails the test"
)]
fn base() -> String {
    let manifest = Manifest::load("format", "valid").unwrap();
    String::from_utf8(manifest.file("files/base.md").unwrap()).unwrap()
}

fn replace_once(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?} must occur once");
    text.replacen(from, to, 1)
}

fn errors(parsed: &Parsed) -> Vec<DiagnosticCode> {
    parsed
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.code)
        .collect()
}

/// Characters that stress scalars: whitespace, YAML indicators, quotes, backslashes, controls
/// that YAML escapes, and multi-byte and combining Unicode.
const ALPHABET: &[char] = &[
    'a',
    'Z',
    '0',
    ' ',
    '\t',
    '#',
    ':',
    '-',
    '?',
    '"',
    '\'',
    '\\',
    '{',
    '}',
    '[',
    ']',
    ',',
    '|',
    '>',
    '&',
    '*',
    '!',
    '%',
    '@',
    '`',
    '~',
    '$',
    '\n',
    '\r',
    '\u{7}',
    '\u{1b}',
    '\u{7f}',
    'é',
    'e',
    '\u{301}',
    '\u{2028}',
    '\u{1f600}',
    '\u{10348}',
    '/',
    '.',
    '=',
];

fn random_string(rng: &mut Rng, max_len: usize) -> String {
    let len = rng.below(max_len + 1);
    (0..len).map(|_| *rng.pick(ALPHABET)).collect()
}

/// A YAML double-quoted scalar holding `text` exactly.
fn yaml_double_quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[test]
fn env_literals_and_argv_literals_round_trip_through_their_escapes() {
    let base = base();
    let mut rng = Rng::new(0x5eed);
    for iteration in 0..300 {
        let text = random_string(&mut rng, 24);
        let env_line = format!("env:\n  VALUE: {}\n", yaml_double_quoted(&text));
        let argv_literal = serde_json::to_string(&text).unwrap();
        let input = replace_once(
            &replace_once(
                &base,
                "timeout_seconds: 10\n",
                &format!("timeout_seconds: 10\n{env_line}"),
            ),
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
            &format!(
                "[\"/usr/bin/printf\", {argv_literal}, {{\"param\": \"word\"}}, \"--flag\", \"-x\"]"
            ),
        );
        let parsed = parse(input.as_bytes());
        assert!(
            parsed.is_valid(),
            "iteration {iteration}: {text:?}: {:?}",
            parsed.diagnostics
        );
        let command = parsed.command.unwrap();
        let env = command.frontmatter.env.as_ref().unwrap();
        assert_eq!(
            env.get("VALUE"),
            Some(&EnvValue::Literal(text.clone())),
            "iteration {iteration}"
        );
        assert_eq!(
            command.run.argv,
            vec![
                ArgvElement::Literal("/usr/bin/printf".into()),
                ArgvElement::Literal(text.clone()),
                ArgvElement::Param("word".into()),
                ArgvElement::Literal("--flag".into()),
                ArgvElement::Literal("-x".into()),
            ],
            "iteration {iteration}"
        );
    }
}

#[test]
fn titles_count_unicode_scalar_values_and_reject_controls() {
    let base = base();
    let mut rng = Rng::new(7);
    let letters: &[char] = &['a', 'é', 'e', '\u{301}', '\u{1f600}', '\u{10348}', ' ', '"'];
    for _ in 0..100 {
        let len = 1 + rng.below(80);
        let title: String = (0..len).map(|_| *rng.pick(letters)).collect();
        let input = replace_once(
            &base,
            "title: Base command",
            &format!("title: {}", yaml_double_quoted(&title)),
        );
        let parsed = parse(input.as_bytes());
        assert!(parsed.is_valid(), "{title:?}: {:?}", parsed.diagnostics);
        assert_eq!(parsed.command.unwrap().frontmatter.title, title);
        let long: String = title
            .chars()
            .chain(std::iter::repeat_n('x', 81 - len))
            .collect();
        let input = replace_once(
            &base,
            "title: Base command",
            &format!("title: {}", yaml_double_quoted(&long)),
        );
        assert_eq!(
            errors(&parse(input.as_bytes())),
            vec![DiagnosticCode::ValueLength]
        );
        let with_control: String = std::iter::once('\u{1b}')
            .chain(title.chars().skip(1))
            .collect();
        let input = replace_once(
            &base,
            "title: Base command",
            &format!("title: {}", yaml_double_quoted(&with_control)),
        );
        assert_eq!(
            errors(&parse(input.as_bytes())),
            vec![DiagnosticCode::ValueFormat]
        );
    }
}

#[test]
fn a_nul_byte_anywhere_is_reported_at_its_offset() {
    let base = base();
    let mut rng = Rng::new(11);
    for _ in 0..100 {
        let at = rng.below(base.len() + 1);
        let mut bytes = base.as_bytes().to_vec();
        bytes.insert(at, 0);
        let parsed = parse(&bytes);
        assert_eq!(parsed.diagnostics.len(), 1);
        let diagnostic = &parsed.diagnostics[0];
        assert_eq!(diagnostic.code, DiagnosticCode::EncodingInvalid);
        assert_eq!(
            (diagnostic.span.start, diagnostic.span.end),
            (at as u64, at as u64 + 1)
        );
        assert!(parsed.command.is_none());
    }
}

#[test]
fn a_duplicate_key_is_reported_at_the_later_key() {
    let base = base();
    let keys = [
        "overcoil",
        "id",
        "name",
        "title",
        "risk",
        "cwd",
        "timeout_seconds",
        "params",
    ];
    let mut rng = Rng::new(13);
    for _ in 0..50 {
        let key = rng.pick(&keys);
        let quoted = rng.chance(2);
        let written = if quoted {
            format!("\"{key}\"")
        } else {
            (*key).to_owned()
        };
        let input = replace_once(
            &base,
            "\n---\n\n# Base",
            &format!("\n{written}: 1\n---\n\n# Base"),
        );
        let parsed = parse(input.as_bytes());
        assert_eq!(
            errors(&parsed),
            vec![DiagnosticCode::YamlDuplicateKey],
            "{key}"
        );
        let start = input.rfind(&format!("\n{written}: 1\n")).unwrap() + 1;
        assert_eq!(
            (
                parsed.diagnostics[0].span.start,
                parsed.diagnostics[0].span.end
            ),
            (start as u64, (start + written.len()) as u64)
        );
    }
}

#[test]
fn ambiguous_scalars_are_rejected_unquoted_and_strings_quoted() {
    let base = base();
    let words = [
        "yes",
        "no",
        "on",
        "off",
        "y",
        "n",
        "true",
        "false",
        "null",
        "~",
        "0755",
        "1_000",
        "1.0.0",
        "2026-09-15",
        "12:30",
        "+1",
        ".5",
        ".inf",
        "-.NaN",
        "0x1f",
    ];
    let mut rng = Rng::new(17);
    for _ in 0..100 {
        let word = rng.pick(&words);
        let cased: String = word
            .chars()
            .map(|c| {
                if rng.chance(2) {
                    c.to_ascii_uppercase()
                } else {
                    c
                }
            })
            .collect();
        let unquoted = replace_once(
            &base,
            "timeout_seconds: 10\n",
            &format!("timeout_seconds: 10\ntags: [{cased}]\n"),
        );
        let parsed = parse(unquoted.as_bytes());
        // Written exactly in lowercase, true, false and null resolve, so a tag made of one fails
        // its type instead; every other spelling is ambiguous.
        let expected = if matches!(cased.as_str(), "true" | "false" | "null") {
            DiagnosticCode::FieldType
        } else {
            DiagnosticCode::YamlAmbiguousScalar
        };
        assert_eq!(errors(&parsed), vec![expected], "{cased}");
        let quoted = replace_once(
            &base,
            "timeout_seconds: 10\n",
            &format!("timeout_seconds: 10\ntags: [\"{cased}\"]\n"),
        );
        let parsed = parse(quoted.as_bytes());
        assert!(parsed.is_valid(), "{cased}: {:?}", parsed.diagnostics);
        assert_eq!(
            parsed.command.unwrap().frontmatter.tags,
            Some(vec![cased.clone()])
        );
    }
}

#[test]
fn files_over_the_size_limit_are_rejected_before_anything_else() {
    let base = base();
    let mut rng = Rng::new(19);
    for _ in 0..8 {
        let extra = 1 + rng.below(4096);
        let mut bytes = base.as_bytes().to_vec();
        bytes.resize(MAX_FILE_SIZE + extra, 0);
        let parsed = parse(&bytes);
        assert_eq!(parsed.diagnostics.len(), 1);
        assert_eq!(parsed.diagnostics[0].code, DiagnosticCode::FileTooLarge);
        assert_eq!(parsed.diagnostics[0].span.start, MAX_FILE_SIZE as u64);
        assert_eq!(parsed.diagnostics[0].span.end, bytes.len() as u64);
        // A caller that knows only the length gets the same diagnostic.
        assert_eq!(
            file_too_large(bytes.len() as u64).as_ref(),
            parsed.diagnostics.first()
        );
    }
    let mut at_limit = replace_once(&base, "```\n", "```\n\n## Padding\n\n").into_bytes();
    at_limit.resize(MAX_FILE_SIZE, b'x');
    at_limit.push(b'\n');
    at_limit.truncate(MAX_FILE_SIZE);
    assert!(parse(&at_limit).is_valid());
    assert_eq!(file_too_large(MAX_FILE_SIZE as u64), None);
}

/// Where a span position puts the end of `bytes`, counted whole as `spec/protocol/envelopes.md`
/// states it: LFs counted for the line, and the last line's scalar values, each ill-formed
/// sequence one replacement character, for the column.
fn end_of(bytes: &[u8]) -> (u64, u64, u64) {
    let line_start = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |index| index + 1);
    let line = bytes.iter().filter(|byte| **byte == b'\n').count() as u64 + 1;
    let column = String::from_utf8_lossy(&bytes[line_start..])
        .chars()
        .count() as u64
        + 1;
    (line, column, bytes.len() as u64)
}

#[test]
fn a_position_counted_in_pieces_is_the_position_of_the_whole() {
    let mut rng = Rng::new(29);
    // Pieces of text that cross lines, scalar values of every width and ill-formed sequences,
    // so a split lands inside each.
    let pieces: [&[u8]; 9] = [
        b"ab",
        b"\n",
        "\u{e9}".as_bytes(),
        "\u{20ac}".as_bytes(),
        "\u{1f600}".as_bytes(),
        b"\xff",
        b"\xe2\x82",
        b"\xf0\x9f",
        b"\r\n",
    ];
    for _ in 0..200 {
        let mut bytes = Vec::new();
        for _ in 0..rng.below(40) {
            bytes.extend_from_slice(rng.pick(&pieces));
        }
        let mut cursor = TextCursor::new();
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            let (piece, after) = rest.split_at(rng.below(rest.len()) + 1);
            cursor.update(piece);
            rest = after;
        }
        assert_eq!(
            (cursor.line(), cursor.column(), cursor.offset()),
            end_of(&bytes),
            "{bytes:?}"
        );
    }
    let empty = TextCursor::new();
    assert_eq!((empty.line(), empty.column(), empty.offset()), (1, 1, 0));
}

#[test]
fn a_revision_taken_in_pieces_is_the_revision_of_the_whole() {
    let mut rng = Rng::new(23);
    for _ in 0..16 {
        let bytes: Vec<u8> = (0..rng.below(5000)).map(|_| rng.next() as u8).collect();
        let mut hasher = RevisionHasher::new();
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            let (piece, after) = rest.split_at(rng.below(rest.len()) + 1);
            hasher.update(piece);
            rest = after;
        }
        assert_eq!(hasher.finish(), full_file_revision(&bytes), "{bytes:?}");
    }
    assert_eq!(RevisionHasher::new().finish(), full_file_revision(b""));
}

#[test]
fn a_sensitive_parameter_can_never_carry_a_default() {
    let base = base();
    let declarations = [
        "type: text\n    default: hello",
        "type: enum\n    values: [a, b]\n    default: a",
        "type: integer\n    default: 3",
        "type: boolean\n    default: true",
        "type: path\n    default: out",
    ];
    for declaration in declarations {
        let input = replace_once(
            &base,
            "    type: text\n    default: hello\n",
            &format!("    {declaration}\n    sensitive: true\n"),
        );
        let parsed = parse(input.as_bytes());
        assert_eq!(
            errors(&parsed),
            vec![DiagnosticCode::ParamConflict],
            "{declaration}"
        );
        assert_eq!(
            parsed.diagnostics[0].field.as_deref(),
            Some("/params/0/default")
        );
    }
}

#[test]
fn empty_values_and_whitespace_behave_as_the_contract_says() {
    let base = base();
    let empty_default = replace_once(&base, "default: hello", "default: \"\"");
    assert!(parse(empty_default.as_bytes()).is_valid());
    let null_default = replace_once(&base, "default: hello", "default:");
    assert_eq!(
        errors(&parse(null_default.as_bytes())),
        vec![DiagnosticCode::FieldType]
    );
    let trailing = replace_once(&base, "risk: low\n", "risk: low   \t\n");
    assert!(parse(trailing.as_bytes()).is_valid());
    let newline_default = replace_once(&base, "default: hello", "default: \"a\\nb\"");
    assert_eq!(
        errors(&parse(newline_default.as_bytes())),
        vec![DiagnosticCode::ParamDefaultInvalid]
    );
    let multiline = replace_once(
        &base,
        "default: hello",
        "default: \"a\\nb\"\n    multiline: true",
    );
    assert!(parse(multiline.as_bytes()).is_valid());
}

#[test]
fn random_edits_never_panic_and_always_yield_a_verdict() {
    let base = base().into_bytes();
    let mut rng = Rng::new(23);
    let bytes_of_interest: &[u8] = b"-:#\n \"'{}[]|>&*!%?\\\r\x00\xc3\xa9\xff\t.~";
    for iteration in 0..3000 {
        let mut input = base.clone();
        for _ in 0..1 + rng.below(4) {
            let at = rng.below(input.len() + 1);
            match rng.below(4) {
                0 => {
                    input.insert(at, *rng.pick(bytes_of_interest));
                }
                1 if at < input.len() => {
                    input.remove(at);
                }
                2 if at < input.len() => {
                    input[at] = *rng.pick(bytes_of_interest);
                }
                _ => input.truncate(at),
            }
        }
        let parsed = parse(&input);
        let has_error = parsed
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error);
        assert_eq!(
            parsed.command.is_some(),
            !has_error,
            "iteration {iteration}: a command exists exactly when nothing is an error"
        );
        let mut previous: Option<(u64, u64, &str)> = None;
        for diagnostic in &parsed.diagnostics {
            assert!(diagnostic.span.start <= diagnostic.span.end);
            assert!(
                diagnostic.span.end <= input.len() as u64,
                "iteration {iteration}"
            );
            let key = (
                diagnostic.span.start,
                diagnostic.span.end,
                diagnostic.code.as_str(),
            );
            assert!(
                previous.is_none_or(|p| p <= key),
                "iteration {iteration}: unsorted"
            );
            previous = Some(key);
        }
    }
}

// ----- serialization and edits -------------------------------------------------------------------

/// Characters a schema string may hold: no control characters, but every YAML indicator, quote,
/// backslash, and multi-byte, combining and line-separator Unicode.
const PRINTABLE: &[char] = &[
    'a',
    'Z',
    '0',
    ' ',
    '#',
    ':',
    '-',
    '?',
    '"',
    '\'',
    '\\',
    '{',
    '}',
    '[',
    ']',
    ',',
    '|',
    '>',
    '&',
    '*',
    '!',
    '%',
    '@',
    '`',
    '~',
    '$',
    'é',
    'e',
    '\u{301}',
    '\u{2028}',
    '\u{1f600}',
    '\u{10348}',
    '/',
    '.',
    '=',
    '\u{a0}',
    '\u{feff}',
];

fn printable(rng: &mut Rng, min: usize, max: usize) -> String {
    let len = min + rng.below(max - min + 1);
    (0..len).map(|_| *rng.pick(PRINTABLE)).collect()
}

fn slug(rng: &mut Rng) -> String {
    format!(
        "{}{}",
        rng.pick(&["a", "b", "c", "zz", "x9", "no", "on"]),
        rng.pick(&["", "-1", "-x", "-yes"])
    )
}

fn distinct(
    rng: &mut Rng,
    min: usize,
    max: usize,
    mut one: impl FnMut(&mut Rng) -> String,
) -> Vec<String> {
    let count = min + rng.below(max - min + 1);
    let mut items: Vec<String> = Vec::new();
    for _ in 0..count {
        let item = one(rng);
        if !items.contains(&item) {
            items.push(item);
        }
    }
    items
}

fn parameter(rng: &mut Rng, name: String) -> Parameter {
    let description = rng.chance(2).then(|| printable(rng, 0, 12));
    let sensitive = rng.chance(3).then(|| rng.chance(2));
    let sensitive_value = sensitive.unwrap_or(false);
    let with_default = !sensitive_value && rng.chance(2);
    match rng.below(5) {
        0 => {
            let default = with_default.then(|| printable(rng, 0, 8));
            let len = default.as_ref().map_or(0, |d| d.chars().count());
            Parameter::Text {
                name,
                description,
                sensitive,
                min_length: rng.chance(2).then_some(0),
                max_length: rng
                    .chance(2)
                    .then(|| (len as u32).max(1) + rng.below(5) as u32),
                pattern: None,
                multiline: rng.chance(2).then(|| rng.chance(2)),
                default,
            }
        }
        1 => {
            let values = distinct(rng, 1, 4, |rng| printable(rng, 1, 6));
            Parameter::Enum {
                name,
                description,
                sensitive,
                default: with_default.then(|| rng.pick(&values).clone()),
                values,
            }
        }
        2 => {
            let min = rng.chance(2).then(|| rng.below(10) as i64 - 5);
            let max = rng
                .chance(2)
                .then(|| min.unwrap_or(0) + rng.below(10) as i64);
            Parameter::Integer {
                name,
                description,
                sensitive,
                default: with_default.then(|| max.or(min).unwrap_or(0)),
                min,
                max,
            }
        }
        3 => Parameter::Boolean {
            name,
            description,
            sensitive,
            default: with_default.then(|| rng.chance(2)),
        },
        _ => {
            let kind = rng.chance(2).then(|| *rng.pick(PathKind::ALL));
            let must_exist = match kind {
                Some(PathKind::File | PathKind::Directory) => rng.chance(2).then_some(true),
                _ => rng.chance(2).then(|| rng.chance(2)),
            };
            Parameter::Path {
                name,
                description,
                sensitive,
                default: with_default.then(|| printable(rng, 1, 8)),
                must_exist,
                kind,
            }
        }
    }
}

fn metadata_value(rng: &mut Rng, depth: usize) -> Value {
    match rng.below(if depth == 0 { 5 } else { 7 }) {
        0 => Value::Null,
        1 => json!(rng.chance(2)),
        2 => json!(rng.below(100) as i64 - 50),
        3 => json!(printable(rng, 0, 6)),
        4 => json!(rng.below(1000) as f64 / 8.0),
        5 => Value::Array(
            (0..rng.below(3))
                .map(|_| metadata_value(rng, depth - 1))
                .collect(),
        ),
        _ => Value::Object(
            (0..rng.below(3))
                .map(|_| (printable(rng, 0, 4), metadata_value(rng, depth - 1)))
                .collect(),
        ),
    }
}

/// A random frontmatter every member of which the schema accepts.
fn frontmatter(rng: &mut Rng) -> Frontmatter {
    let hex: String = (0..32).map(|_| *rng.pick(&['0', '9', 'a', 'f'])).collect();
    let names = distinct(rng, 0, 4, |rng| {
        (*rng.pick(&["a", "b1", "c_d", "word", "n", "y", "no", "off"])).to_owned()
    });
    let env_names = distinct(rng, 0, 3, |rng| {
        (*rng.pick(&["A", "_a", "Z9_", "x", "NO", "yes", "OC", "OCX", "On"])).to_owned()
    });
    let risk = *rng.pick(Risk::ALL);
    // `automatic` is valid only with `risk: low`, so another risk writes `touch_id` or nothing.
    let run = rng.chance(2).then(|| match risk {
        Risk::Low => *rng.pick(RunSetting::ALL),
        Risk::Confirm | Risk::Destructive => RunSetting::TouchId,
    });
    let params: Option<Vec<Parameter>> = rng.chance(2).then(|| {
        names
            .iter()
            .map(|name| parameter(rng, name.clone()))
            .collect()
    });
    let schedule = schedule(rng, params.as_deref().unwrap_or(&[]));
    let buttons = rng.chance(2).then(|| match rng.pick(&[0, 1, 2]) {
        0 => vec![Button::Raycast],
        1 => vec![Button::StreamDeck],
        _ => vec![Button::StreamDeck, Button::Raycast],
    });
    Frontmatter {
        buttons,
        overcoil: 1,
        id: format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        ),
        name: slug(rng),
        title: printable(rng, 1, 20),
        description: rng.chance(2).then(|| {
            let mut text = printable(rng, 0, 20);
            if rng.chance(2) {
                text.push_str("\n\tline");
            }
            text
        }),
        tags: rng
            .chance(2)
            .then(|| distinct(rng, 0, 3, |rng| printable(rng, 1, 6))),
        risk,
        run,
        schedule,
        params,
        cwd: if rng.chance(2) {
            Cwd::Absolute(format!("/{}", printable(rng, 0, 8)))
        } else {
            Cwd::Workspace {
                workspace: slug(rng),
                path: format!("{}{}", rng.pick(&[".", "a", "é"]), printable(rng, 0, 6)),
            }
        },
        env: rng.chance(2).then(|| {
            env_names
                .iter()
                .map(|name| {
                    let value = if rng.chance(3) {
                        EnvValue::Secret(SecretReference {
                            secret: slug(rng).replace('-', "_"),
                        })
                    } else {
                        EnvValue::Literal(random_string(rng, 10))
                    };
                    (name.clone(), value)
                })
                .collect()
        }),
        profiles: rng.chance(2).then(|| distinct(rng, 0, 2, slug)),
        timeout_seconds: rng.chance(2).then(|| 1 + rng.below(3600) as u32),
        success_exit_codes: rng.chance(2).then(|| {
            let mut codes: Vec<u8> = (0..1 + rng.below(3))
                .map(|_| rng.below(256) as u8)
                .collect();
            codes.dedup();
            codes.sort_unstable();
            codes.dedup();
            codes
        }),
        enabled: rng.chance(2).then(|| rng.chance(2)),
        metadata: rng.chance(2).then(|| {
            (0..rng.below(3))
                .map(|_| (printable(rng, 0, 4), metadata_value(rng, 3)))
                .collect()
        }),
        aliases: rng
            .chance(3)
            .then(|| (0..rng.below(3)).map(|_| printable(rng, 0, 6)).collect()),
        cssclasses: rng
            .chance(3)
            .then(|| (0..rng.below(3)).map(|_| printable(rng, 0, 6)).collect()),
    }
}

/// A random timing the scheduling grammar accepts.
fn timing(rng: &mut Rng) -> Timing {
    let zone =
        (*rng.pick(&["UTC", "Europe/Belgrade", "America/Argentina/Buenos_Aires"])).to_owned();
    let times = distinct(rng, 1, 3, |rng| {
        format!("{:02}:{:02}", rng.below(24), rng.below(60))
    });
    match rng.below(4) {
        0 => Timing::Once {
            local: format!(
                "2027-{:02}-{:02}T{:02}:00:00",
                1 + rng.below(12),
                1 + rng.below(28),
                rng.below(24)
            ),
            time_zone: zone,
        },
        1 => Timing::Interval {
            anchor: format!("2026-11-{:02}T08:30:00Z", 1 + rng.below(30)),
            every_seconds: 61 + rng.below(100_000) as u64,
        },
        2 => Timing::Daily {
            times,
            time_zone: zone,
        },
        _ => {
            let mut days: Vec<Weekday> = Vec::new();
            for _ in 0..1 + rng.below(3) {
                let day = *rng.pick(Weekday::ALL);
                if !days.contains(&day) {
                    days.push(day);
                }
            }
            Timing::Weekly {
                days,
                times,
                time_zone: zone,
            }
        }
    }
}

/// A random `schedule` for these parameters, or none: a command that declares a sensitive
/// parameter or one with no default can't have one here, so it gets none, and an entry's inputs
/// repeat some of the defaults, which are valid values by construction.
#[expect(
    clippy::unwrap_used,
    reason = "a test helper over declarations the generator wrote, each a mapping with a name"
)]
fn schedule(rng: &mut Rng, params: &[Parameter]) -> Option<Vec<ScheduleEntry>> {
    let declared: Vec<Value> = params
        .iter()
        .map(|param| serde_json::to_value(param).unwrap())
        .collect();
    let schedulable = declared
        .iter()
        .all(|param| param["sensitive"] != json!(true) && !param["default"].is_null());
    if !schedulable || !rng.chance(2) {
        return None;
    }
    Some(
        (0..1 + rng.below(3))
            .map(|_| ScheduleEntry {
                timing: timing(rng),
                inputs: rng.chance(2).then(|| {
                    declared
                        .iter()
                        .filter(|_| rng.chance(2))
                        .map(|param| {
                            let name = param["name"].as_str().unwrap().to_owned();
                            (
                                name,
                                serde_json::from_value(param["default"].clone()).unwrap(),
                            )
                        })
                        .collect()
                }),
                missed: rng.chance(2).then(|| {
                    if rng.chance(2) {
                        Missed::Skip
                    } else {
                        Missed::RunLatest {
                            max_lateness_seconds: 61 + rng.below(3600) as u64,
                        }
                    }
                }),
                overlap: rng.chance(2).then(|| *rng.pick(Overlap::ALL)),
            })
            .collect(),
    )
}

/// A random bash source with at least one non-blank line and fence-like lines.
fn source(rng: &mut Rng) -> String {
    let mut lines: Vec<String> = (0..rng.below(4))
        .map(|_| {
            (*rng.pick(&["", "  ", "```", "````x", "~~~", "echo \"$OC_A\"", "\tx  "])).to_owned()
        })
        .collect();
    lines.push("printf '%s\\n' \"$OC_WORD\"".to_owned());
    let mut text = lines.join("\n");
    if rng.chance(2) {
        text.push('\n');
    }
    text
}

/// A body with random prose that starts after a word, so it never opens a fence, a heading or
/// any other block that could swallow the Run section.
fn body(rng: &mut Rng, run_source: &str) -> String {
    let prose = format!(
        "\n# Title\n\nProse {}\n\n",
        printable(rng, 0, 20).replace('\n', " ")
    );
    let after = if rng.chance(2) {
        "\n## Notes\n\nMore prose.\n"
    } else {
        ""
    };
    format!("{prose}{}{after}", run_section(Runner::Bash, run_source))
}

fn normalized(run_source: &str) -> String {
    if run_source.ends_with('\n') {
        run_source.to_owned()
    } else {
        format!("{run_source}\n")
    }
}

#[test]
fn serialized_files_parse_back_to_the_same_structure_and_serialize_idempotently() {
    let mut rng = Rng::new(29);
    for iteration in 0..400 {
        let front = frontmatter(&mut rng);
        let run_source = source(&mut rng);
        let body = body(&mut rng, &run_source);
        let text = serialize(&front, &body);
        let parsed = parse(text.as_bytes());
        assert!(
            parsed.is_valid(),
            "iteration {iteration}:\n{text}\n{:?}",
            parsed.diagnostics
        );
        let command = parsed.command.unwrap();
        assert_eq!(command.frontmatter, front, "iteration {iteration}:\n{text}");
        assert_eq!(
            command.run.source,
            normalized(&run_source),
            "iteration {iteration}"
        );
        assert_eq!(
            &text.as_bytes()[command.body.start as usize..],
            body.as_bytes(),
            "iteration {iteration}"
        );
        let again = serialize(&command.frontmatter, &body);
        assert_eq!(
            again, text,
            "iteration {iteration}: serialization isn't idempotent"
        );
        // The same structure built another way yields the same bytes.
        let rebuilt: Frontmatter =
            serde_json::from_value(serde_json::to_value(&front).unwrap()).unwrap();
        assert_eq!(serialize(&rebuilt, &body), text, "iteration {iteration}");
    }
}

#[test]
fn the_digest_ignores_style_prose_and_written_defaults_and_follows_behavior() {
    let mut rng = Rng::new(31);
    for iteration in 0..200 {
        let front = frontmatter(&mut rng);
        let run_source = source(&mut rng);
        let text = serialize(&front, &body(&mut rng, &run_source));
        let command = parse(text.as_bytes()).command.unwrap();
        let digest = executable_digest(&command);

        // Every excluded member and the prose change, and every default is written out.
        let mut explicit = front.clone();
        explicit.title = "Another title".to_owned();
        explicit.name = "another-name".to_owned();
        explicit.description = Some("Another description.".to_owned());
        explicit.tags = Some(vec!["other".to_owned()]);
        explicit.enabled = Some(!front.enabled.unwrap_or(true));
        explicit.buttons = match front.buttons {
            Some(_) => None,
            None => Some(vec![Button::Raycast, Button::StreamDeck]),
        };
        explicit.metadata = Some(serde_json::Map::new());
        explicit.aliases = Some(vec!["alias".to_owned()]);
        explicit.cssclasses = None;
        explicit.timeout_seconds = Some(front.timeout_seconds.unwrap_or(60));
        explicit.success_exit_codes = Some(front.success_exit_codes.clone().unwrap_or(vec![0]));
        explicit.profiles = Some(front.profiles.clone().unwrap_or_default());
        explicit.env = Some(front.env.clone().unwrap_or_default());
        explicit.run = Some(front.run_setting());
        explicit.schedule = front.schedule.as_ref().map(|entries| {
            entries
                .iter()
                .map(|entry| ScheduleEntry {
                    timing: entry.timing.clone(),
                    inputs: Some(entry.inputs_in_force()),
                    missed: Some(entry.missed_in_force()),
                    overlap: Some(entry.overlap_in_force()),
                })
                .collect()
        });
        explicit.params = Some(
            front
                .params
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|parameter| match parameter {
                    Parameter::Text {
                        name,
                        sensitive,
                        default,
                        min_length,
                        max_length,
                        pattern,
                        multiline,
                        ..
                    } => Parameter::Text {
                        name,
                        description: Some("d".to_owned()),
                        sensitive: Some(sensitive.unwrap_or(false)),
                        default,
                        min_length: Some(min_length.unwrap_or(0)),
                        max_length: Some(max_length.unwrap_or(4096)),
                        pattern,
                        multiline: Some(multiline.unwrap_or(false)),
                    },
                    Parameter::Path {
                        name,
                        sensitive,
                        default,
                        must_exist,
                        kind,
                        ..
                    } => {
                        let kind = kind.unwrap_or(PathKind::Any);
                        Parameter::Path {
                            name,
                            description: None,
                            sensitive: Some(sensitive.unwrap_or(false)),
                            default,
                            must_exist: Some(
                                must_exist.unwrap_or(false)
                                    || matches!(kind, PathKind::File | PathKind::Directory),
                            ),
                            kind: Some(kind),
                        }
                    }
                    other => other,
                })
                .collect(),
        );
        let same_body = format!(
            "\n# Other prose\n\n{}\n## Notes\n\nChanged.\n",
            run_section(Runner::Bash, &run_source)
        );
        let same = parse(serialize(&explicit, &same_body).as_bytes())
            .command
            .unwrap();
        assert_eq!(executable_digest(&same), digest, "iteration {iteration}");
        assert_eq!(
            schema_digest(&same),
            schema_digest(&command),
            "iteration {iteration}"
        );
        assert_eq!(
            CanonicalForm::from_command(&same),
            CanonicalForm::from_command(&command)
        );

        // A trailing space in the source, or a different timeout, changes it.
        let changed_source = format!("{} ", normalized(&run_source).trim_end_matches('\n'));
        let changed = parse(serialize(&front, &body(&mut rng, &changed_source)).as_bytes())
            .command
            .unwrap();
        assert_ne!(executable_digest(&changed), digest, "iteration {iteration}");
        let mut other_timeout = front.clone();
        other_timeout.timeout_seconds = Some(front.timeout_seconds.map_or(61, |t| t % 3600 + 1));
        let changed = parse(serialize(&other_timeout, &body(&mut rng, &run_source)).as_bytes())
            .command
            .unwrap();
        assert_ne!(executable_digest(&changed), digest, "iteration {iteration}");

        // A low-risk command's run setting is behavior; another risk has only `touch_id`.
        if front.risk == Risk::Low {
            let mut other_run = front.clone();
            other_run.run = Some(match front.run_setting() {
                RunSetting::Automatic => RunSetting::TouchId,
                RunSetting::TouchId => RunSetting::Automatic,
            });
            let changed = parse(serialize(&other_run, &body(&mut rng, &run_source)).as_bytes())
                .command
                .unwrap();
            assert_ne!(executable_digest(&changed), digest, "iteration {iteration}");
        }

        // A schedule is behavior: removing one, or adding one where the command can have one.
        let mut other_schedule = front.clone();
        other_schedule.schedule = match &front.schedule {
            Some(_) => None,
            None => schedule(&mut rng, front.params.as_deref().unwrap_or(&[])),
        };
        if other_schedule.schedule != front.schedule {
            let changed =
                parse(serialize(&other_schedule, &body(&mut rng, &run_source)).as_bytes())
                    .command
                    .unwrap();
            assert_ne!(executable_digest(&changed), digest, "iteration {iteration}");
            assert_eq!(
                schema_digest(&changed),
                schema_digest(&command),
                "iteration {iteration}"
            );
        }
    }
}

/// One declaration with one member the canonical form carries changed, still valid.
fn with_one_member_changed(parameter: &Parameter) -> Parameter {
    let mut changed = parameter.clone();
    match &mut changed {
        Parameter::Text { max_length, .. } => *max_length = Some(max_length.unwrap_or(4096) + 1),
        Parameter::Enum { values, .. } => values.push("a value no generator writes".to_owned()),
        Parameter::Integer { min, .. } => *min = Some(min.map_or(-100, |min| min - 1)),
        Parameter::Boolean {
            sensitive, default, ..
        } => match default {
            Some(value) => *value = !*value,
            None => *sensitive = Some(!sensitive.unwrap_or(false)),
        },
        Parameter::Path {
            kind, must_exist, ..
        } => {
            if kind.unwrap_or(PathKind::Any) == PathKind::Any {
                *kind = Some(PathKind::File);
                *must_exist = None;
            } else {
                *kind = Some(PathKind::Any);
            }
        }
    }
    changed
}

#[expect(
    clippy::unwrap_used,
    reason = "a test helper; the assertion above names the file that failed"
)]
fn parsed_command(front: &Frontmatter, body: &str) -> overcoil_format::Command {
    let text = serialize(front, body);
    let parsed = parse(text.as_bytes());
    assert!(parsed.is_valid(), "{text}\n{:?}", parsed.diagnostics);
    parsed.command.unwrap()
}

/// A body with fixed prose, so no generated prose can open a fence around the Run section.
fn plain_body(run_source: &str) -> String {
    format!(
        "\n# Title\n\nProse.\n\n{}",
        run_section(Runner::Bash, run_source)
    )
}

#[test]
fn the_schema_digest_follows_the_declarations_and_nothing_else() {
    let mut rng = Rng::new(37);
    for iteration in 0..200 {
        let front = frontmatter(&mut rng);
        let run_source = source(&mut rng);
        let command = parsed_command(&front, &plain_body(&run_source));
        let digest = schema_digest(&command);
        let params = front.params.clone().unwrap_or_default();

        // Every behavior member outside the declarations, the Run block, the prose, the inert
        // members and every parameter description change; the schema digest doesn't.
        let mut other = front.clone();
        other.id = "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f".to_owned();
        other.name = "other-name".to_owned();
        other.title = "Other title".to_owned();
        other.description = Some("Other.".to_owned());
        other.tags = Some(vec!["other".to_owned()]);
        other.risk = if front.risk == Risk::Low {
            Risk::Destructive
        } else {
            Risk::Low
        };
        other.run = Some(RunSetting::TouchId);
        other.cwd = Cwd::Absolute("/somewhere/else/entirely".to_owned());
        other.env = Some(
            [(
                "OTHER_VARIABLE".to_owned(),
                EnvValue::Literal("x".to_owned()),
            )]
            .into(),
        );
        other.profiles = Some(vec!["another-profile-name".to_owned()]);
        other.timeout_seconds = Some(front.timeout_seconds.map_or(61, |t| t % 3600 + 1));
        other.success_exit_codes = Some(vec![0, 255]);
        other.enabled = Some(!front.enabled.unwrap_or(true));
        other.metadata = Some(serde_json::Map::new());
        other.params = front.params.as_ref().map(|params| {
            params
                .iter()
                .cloned()
                .map(|mut parameter| {
                    match &mut parameter {
                        Parameter::Text { description, .. }
                        | Parameter::Enum { description, .. }
                        | Parameter::Integer { description, .. }
                        | Parameter::Boolean { description, .. }
                        | Parameter::Path { description, .. } => {
                            *description = Some("A description no generator writes.".to_owned());
                        }
                    }
                    parameter
                })
                .collect()
        });
        let other_source = format!("{}\necho other", normalized(&run_source));
        let unchanged = parsed_command(&other, &plain_body(&other_source));
        assert_ne!(
            executable_digest(&unchanged),
            executable_digest(&command),
            "iteration {iteration}"
        );
        assert_eq!(schema_digest(&unchanged), digest, "iteration {iteration}");

        // Adding, removing, reordering, renaming or changing any one declaration changes it.
        let mut variants: Vec<Vec<Parameter>> = Vec::new();
        let mut added = params.clone();
        added.push(Parameter::Boolean {
            name: "added_by_the_test".to_owned(),
            description: None,
            sensitive: None,
            default: None,
        });
        variants.push(added);
        if !params.is_empty() {
            let index = rng.below(params.len());
            let mut removed = params.clone();
            removed.remove(index);
            variants.push(removed);
            let mut renamed = params.clone();
            match &mut renamed[index] {
                Parameter::Text { name, .. }
                | Parameter::Enum { name, .. }
                | Parameter::Integer { name, .. }
                | Parameter::Boolean { name, .. }
                | Parameter::Path { name, .. } => *name = "renamed_by_the_test".to_owned(),
            }
            variants.push(renamed);
            let mut changed = params.clone();
            changed[index] = with_one_member_changed(&params[index]);
            variants.push(changed);
        }
        if params.len() >= 2 {
            let mut reordered = params.clone();
            reordered.swap(0, params.len() - 1);
            variants.push(reordered);
        }
        for (variant, declarations) in variants.into_iter().enumerate() {
            // A schedule's inputs follow the declarations they were written for, and the
            // parameter-schema digest doesn't cover them, so the variant has none.
            let mut changed = front.clone();
            changed.params = Some(declarations);
            changed.schedule = None;
            let command = parsed_command(&changed, &plain_body(&run_source));
            assert_ne!(
                schema_digest(&command),
                digest,
                "iteration {iteration}, variant {variant}"
            );
        }
    }
}

/// The lines a top-level member occupies in a file this crate serialized: from its key at the
/// start of a line to the next line that doesn't continue it.
fn member_lines(text: &str, key: &str) -> Option<(usize, usize)> {
    let start = text.find(&format!("\n{key}:"))? + 1;
    let mut end = start;
    loop {
        end = text[end..].find('\n').map_or(text.len(), |at| end + at + 1);
        if !text.as_bytes().get(end).is_some_and(|&b| b == b' ') {
            return Some((start, end));
        }
    }
}

#[test]
fn edits_change_one_member_or_the_source_and_leave_every_other_byte_in_place() {
    let base = base();
    let mut rng = Rng::new(37);
    for iteration in 0..300 {
        let (text, front) = if rng.chance(4) {
            let front = parse(base.as_bytes()).command.unwrap().frontmatter;
            (base.clone(), front)
        } else {
            let front = frontmatter(&mut rng);
            let run_source = source(&mut rng);
            (serialize(&front, &body(&mut rng, &run_source)), front)
        };
        let other = frontmatter(&mut rng);
        let front_json = serde_json::to_value(&front).unwrap();
        let other_json = serde_json::to_value(&other).unwrap();
        let keys: Vec<&String> = other_json
            .as_object()
            .unwrap()
            .keys()
            .chain(front_json.as_object().unwrap().keys())
            .collect();
        let key = (*rng.pick(&keys)).clone();
        let lines = member_lines(&text, &key);
        let (edited, expected) = match other_json.get(&key) {
            Some(value) => {
                let mut expected = front_json.clone();
                expected[&key] = value.clone();
                (set_member(text.as_bytes(), &key, value).unwrap(), expected)
            }
            None => {
                let mut expected = front_json.clone();
                expected.as_object_mut().unwrap().remove(&key);
                (remove_member(text.as_bytes(), &key).unwrap(), expected)
            }
        };
        // A member edit yields a valid file, except that replacing or removing `params` can
        // leave an argv reference undeclared, the one rule that crosses from the body into the
        // frontmatter, replacing `run` or `risk` can pair `run: automatic` with a risk other
        // than `low`, and replacing `params` or `schedule` can leave a schedule's inputs out of
        // step with the declarations.
        let parsed = parse(&edited);
        if parsed.is_valid() {
            let command = parsed.command.unwrap();
            assert_eq!(
                serde_json::to_value(&command.frontmatter).unwrap(),
                expected,
                "iteration {iteration} ({key})"
            );
        } else {
            let allowed = |diagnostic: &overcoil_format::Diagnostic| {
                let schedule_rule = diagnostic
                    .field
                    .as_deref()
                    .is_some_and(|field| field.starts_with("/schedule"))
                    && matches!(
                        diagnostic.code,
                        DiagnosticCode::FieldUnknown
                            | DiagnosticCode::FieldMissing
                            | DiagnosticCode::ValueNotAllowed
                    );
                match key.as_str() {
                    "params" => {
                        diagnostic.code == DiagnosticCode::ArgvParamUndeclared || schedule_rule
                    }
                    "schedule" => schedule_rule,
                    "run" | "risk" => diagnostic.code == DiagnosticCode::ValueNotAllowed,
                    _ => false,
                }
            };
            assert!(
                parsed
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == Severity::Error)
                    .all(allowed),
                "iteration {iteration} ({key}):\n{}\n{:?}",
                String::from_utf8_lossy(&edited),
                parsed.diagnostics
            );
        }
        // Bytes before the member's first line and after its last keep their place.
        let (start, end) = lines.unwrap_or_else(|| {
            let closing = text.rfind("\n---\n").unwrap() + 1;
            (closing, closing)
        });
        assert_eq!(
            &edited[..start],
            &text.as_bytes()[..start],
            "iteration {iteration} ({key})"
        );
        let suffix = text.len() - end;
        assert_eq!(
            &edited[edited.len() - suffix..],
            &text.as_bytes()[end..],
            "iteration {iteration} ({key})"
        );

        // The Run source is replaced between the fences, and nothing else moves. The base
        // fixture's block is argv, so its new source is JSON.
        let runner = parse(text.as_bytes()).command.unwrap().run.runner;
        let new_source = if runner == Runner::Argv {
            "[\"/usr/bin/printf\", {\"param\": \"word\"}, \"x\"]".to_owned()
        } else {
            source(&mut rng)
        };
        // A source line that would close the file's fence is refused, and nothing else is.
        let opening = format!("{runner}\n");
        let fence_end = text.find(&opening).unwrap() + opening.len();
        let fence_len = text[..fence_end - opening.len()]
            .bytes()
            .rev()
            .take_while(|&b| b == b'`')
            .count();
        let closes = normalized(&new_source).split('\n').any(|line| {
            let run = line.bytes().take_while(|&b| b == b'`').count();
            run >= fence_len && line[run..].bytes().all(|b| b == b' ' || b == b'\t')
        });
        let edited = match set_run_source(text.as_bytes(), &new_source) {
            Ok(edited) => {
                assert!(
                    !closes,
                    "iteration {iteration}: a closing line was accepted"
                );
                edited
            }
            Err(error) => {
                assert!(
                    closes && error == overcoil_format::EditError::SourceClosesFence,
                    "iteration {iteration}: {error:?}"
                );
                continue;
            }
        };
        let command = parse(&edited).command.unwrap_or_else(|| {
            panic!(
                "iteration {iteration}:\n{}",
                String::from_utf8_lossy(&edited)
            )
        });
        assert_eq!(command.run.source, normalized(&new_source));
        assert_eq!(command.frontmatter, front);
        let closing_line = format!("\n{}\n", "`".repeat(fence_len));
        let closing = text[fence_end..]
            .find(&closing_line)
            .map_or(text.len(), |at| fence_end + at + 1);
        assert_eq!(&edited[..fence_end], &text.as_bytes()[..fence_end]);
        let suffix = text.len() - closing;
        assert_eq!(
            &edited[edited.len() - suffix..],
            &text.as_bytes()[closing..]
        );
    }
}
