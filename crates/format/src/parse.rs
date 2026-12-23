//! Parsing a command file's bytes: the stages of `spec/format/diagnostics.md`.
//!
//! The first five stages each stop at their first problem; the sixth reports every problem it
//! finds in the frontmatter and the body. Nothing here reads a file, the clock or the
//! environment: the caller passes bytes and receives structure, spans and diagnostics.
//!
//! [`parse`] reads format version 1, the version every caller that runs a command runs, and
//! reports a version 2 file as `format_version_unsupported`, as the format area allows an
//! implementation of version 1 alone to (`spec/format/README.md`, versions). So a version 2
//! file is refused wherever commands run, rather than run with rules nothing enforces.
//! [`parse_document`] reads versions 1 and 2, and judges a version 1 file exactly as [`parse`]
//! does.

use std::collections::HashSet;

use crate::argv::{self, ArgvElement};
use crate::body::{self, Block, RunBlock as FoundRunBlock};
use crate::canonical::CanonicalForm;
use crate::diagnostic::{ByteSpan, Diagnostic, DiagnosticCode, Severity};
use crate::digest::sha256_hex;
use crate::flow_check;
use crate::frontmatter::{Button, Frontmatter, RunSetting, Runner};
use crate::lines::{line_bounds, next_line_start};
use crate::v2;
use crate::v2::Kind;
use crate::validate::{self, Version};
use crate::yaml::{self, Node, Value, span};

/// The largest command file, in bytes.
pub const MAX_FILE_SIZE: usize = 1_048_576;

/// The outcome of parsing a command file's bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    /// The parsed command, present exactly when no diagnostic is an error.
    pub command: Option<Command>,
    /// Every diagnostic, sorted by span start, span end and code.
    pub diagnostics: Vec<Diagnostic>,
}

impl Parsed {
    /// Whether the file has no error; warnings never make it invalid.
    pub fn is_valid(&self) -> bool {
        !self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }
}

/// A command file that passed every check.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub frontmatter: Frontmatter,
    pub run: RunBlock,
    /// Where each top-level frontmatter member sits in the original file, in file order.
    pub members: Vec<MemberSpan>,
    /// The Markdown body in the original file: every byte after the closing `---` line, which
    /// [`serialize`](crate::serialize) takes as the body of a file it writes.
    pub body: ByteSpan,
}

/// Where one top-level frontmatter member sits, so a finding about it can point at the key or
/// the value as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberSpan {
    pub key: String,
    pub key_span: ByteSpan,
    pub value_span: ByteSpan,
    /// For a mapping value, each entry's key and the span of that key; empty otherwise.
    pub entries: Vec<(String, ByteSpan)>,
}

/// The Run block of a valid command file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunBlock {
    pub runner: Runner,
    /// The content lines, each terminated by LF: what an `argv` block is parsed from and exactly
    /// the bytes a `bash` block runs.
    pub source: String,
    /// The block's content lines in the original file, from the first content byte to the start
    /// of the closing fence line.
    pub span: ByteSpan,
    /// The parsed elements of an `argv` block; empty for a `bash` block.
    pub argv: Vec<ArgvElement>,
    /// The span of each `argv` element in the original file, in the same order as `argv`.
    pub argv_spans: Vec<ByteSpan>,
}

/// The outcome of parsing a command file of either format version.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedDocument {
    /// The parsed command, present exactly when no diagnostic is an error.
    pub document: Option<Document>,
    /// Every diagnostic, sorted by span start, span end and code.
    pub diagnostics: Vec<Diagnostic>,
}

impl ParsedDocument {
    /// Whether the file has no error; warnings never make it invalid.
    pub fn is_valid(&self) -> bool {
        !self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }
}

/// A valid command file of format version 1 or 2.
#[derive(Debug, Clone, PartialEq)]
pub enum Document {
    V1(Box<Command>),
    V2(Box<v2::Command>),
}

impl Document {
    /// The canonical bytes of the file's version: version 1's canonical form for a version 1
    /// file, version 2's, by RFC 8785, for a version 2 file.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        match self {
            Self::V1(command) => CanonicalForm::from_command(command).to_bytes(),
            Self::V2(command) => command.canonical_bytes(),
        }
    }

    /// The schema form's bytes, drawn from the canonical form of the file's version.
    pub fn schema_bytes(&self) -> Vec<u8> {
        match self {
            Self::V1(command) => CanonicalForm::from_command(command).schema_bytes(),
            Self::V2(command) => command.schema_bytes(),
        }
    }

    /// The executable digest: the SHA-256 of [`canonical_bytes`](Self::canonical_bytes).
    pub fn executable_digest(&self) -> String {
        sha256_hex(&self.canonical_bytes())
    }

    /// The parameter-schema digest: the SHA-256 of [`schema_bytes`](Self::schema_bytes).
    pub fn schema_digest(&self) -> String {
        match self {
            Self::V1(command) => crate::schema_digest(command),
            Self::V2(command) => command.schema_digest(),
        }
    }

    /// The run setting in force: the file's `run`, or its default from `risk`.
    pub fn run_setting(&self) -> RunSetting {
        match self {
            Self::V1(command) => command.frontmatter.run_setting(),
            Self::V2(command) => command.frontmatter.run_setting(),
        }
    }

    /// The buttons the file lists, in [`Button::ALL`]'s order (`spec/format/parsing.md`, the
    /// buttons).
    pub fn buttons(&self) -> Vec<Button> {
        match self {
            Self::V1(command) => command.frontmatter.buttons(),
            Self::V2(command) => command.frontmatter.buttons(),
        }
    }
}

/// Parses a command file's bytes as format version 1, reporting a file that declares any other
/// version, version 2 included, as `format_version_unsupported`.
pub fn parse(bytes: &[u8]) -> Parsed {
    let (document, diagnostics) = run(bytes, false);
    Parsed {
        command: match document {
            Some(Document::V1(command)) => Some(*command),
            _ => None,
        },
        diagnostics,
    }
}

/// Parses a command file's bytes as the format version it declares, 1 or 2. A version 1 file
/// gets exactly the diagnostics, command and digests [`parse`] gives it.
pub fn parse_document(bytes: &[u8]) -> ParsedDocument {
    let (document, diagnostics) = run(bytes, true);
    ParsedDocument {
        document,
        diagnostics,
    }
}

/// Runs the stages, accepting version 2 when `two` is true, and sorts the diagnostics.
fn run(bytes: &[u8], two: bool) -> (Option<Document>, Vec<Diagnostic>) {
    let mut diagnostics = Vec::new();
    let document = stages(bytes, two, &mut diagnostics);
    diagnostics.sort_by(|a, b| {
        (a.span.start, a.span.end, a.code.as_str()).cmp(&(
            b.span.start,
            b.span.end,
            b.code.as_str(),
        ))
    });
    let valid = !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error);
    (document.filter(|_| valid), diagnostics)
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

/// Stage 1 for a file of `length` bytes: the `file_too_large` diagnostic when it is longer than
/// [`MAX_FILE_SIZE`], spanning from the limit to the end of the file, and none otherwise. A
/// caller that knows a file's length refuses it here without holding its bytes; parsing the
/// bytes reports the same diagnostic.
pub fn file_too_large(length: u64) -> Option<Diagnostic> {
    let limit = MAX_FILE_SIZE as u64;
    (length > limit).then(|| Diagnostic {
        code: DiagnosticCode::FileTooLarge,
        severity: Severity::Error,
        span: ByteSpan {
            start: limit,
            end: length,
        },
        field: None,
        message: Some("The file is longer than 1 MiB.".to_owned()),
    })
}

/// A file's layout after the first five stages: where the frontmatter text and the body are, and
/// the resolved frontmatter. Edits locate the bytes they replace through it.
pub(crate) struct Layout {
    /// The start of the closing `---` line, where the frontmatter text ends.
    pub text_end: usize,
    /// The first byte after the closing `---` line.
    pub body_start: usize,
    pub root: Node,
    /// The version the file declares, or version 1 when it declares none.
    pub version: Version,
}

/// Runs stages 1 to 5 for a file of version 1 or 2, each of which stops at its first problem.
pub(crate) fn layout(bytes: &[u8]) -> Result<Layout, Diagnostic> {
    layout_of(bytes, true)
}

/// Runs stages 1 to 5, accepting version 2 when `two` is true.
fn layout_of(bytes: &[u8], two: bool) -> Result<Layout, Diagnostic> {
    // Stage 1: size, before any other work.
    if let Some(diagnostic) = file_too_large(bytes.len() as u64) {
        return Err(diagnostic);
    }

    // Stage 2: encoding, reporting the lowest offset.
    if let Some(diagnostic) = encoding_problem(bytes) {
        return Err(diagnostic);
    }

    // Stage 3: structure.
    let (text_start, text_end, body_start) = structure(bytes)?;

    // Stage 4: version, before the YAML subset applies.
    let version = declared_version(bytes, text_start, text_end, two)?;

    // Stage 5: the YAML subset.
    let depth = match version {
        Version::One => yaml::MAX_DEPTH,
        Version::Two => yaml::MAX_DEPTH_2,
    };
    let root = yaml::parse_frontmatter(bytes, text_start, text_end, depth, validate::TOP_LEVEL_2)
        .map_err(|error| yaml_diagnostic(error, Text::Frontmatter(version)))?;
    Ok(Layout {
        text_end,
        body_start,
        root,
        version,
    })
}

fn yaml_diagnostic(yaml::Error { code, span }: yaml::Error, text: Text) -> Diagnostic {
    Diagnostic {
        code,
        severity: Severity::Error,
        span,
        field: None,
        message: Some(yaml_message(code, text).to_owned()),
    }
}

fn stages(bytes: &[u8], two: bool, diagnostics: &mut Vec<Diagnostic>) -> Option<Document> {
    let layout = match layout_of(bytes, two) {
        Ok(layout) => layout,
        Err(diagnostic) => {
            diagnostics.push(diagnostic);
            return None;
        }
    };
    match layout.version {
        Version::One => {
            version_1(bytes, layout, diagnostics).map(|command| Document::V1(Box::new(command)))
        }
        Version::Two => {
            version_2(bytes, layout, diagnostics).map(|command| Document::V2(Box::new(command)))
        }
    }
}

/// Stage 6 for a version 1 file.
fn version_1(bytes: &[u8], layout: Layout, diagnostics: &mut Vec<Diagnostic>) -> Option<Command> {
    let Layout {
        body_start, root, ..
    } = layout;
    let validation = validate::validate(&root, span(0, 3), Version::One);
    diagnostics.extend(validation.diagnostics);
    let body = body::scan(bytes, body_start, false);
    diagnostics.extend(body.diagnostics);
    let run = body.run?;
    let Block::Process(runner) = run.block else {
        return None;
    };
    let (argv, argv_spans) = match runner {
        Runner::Argv => {
            let (elements, argv_diagnostics) = argv::check(
                bytes,
                run.content_start,
                run.content_end,
                validation.declared.as_ref(),
            );
            diagnostics.extend(argv_diagnostics);
            (
                elements?,
                argv::element_spans(bytes, run.content_start, run.content_end),
            )
        }
        Runner::Bash => (Vec::new(), Vec::new()),
    };
    let root = validate::defined_members(&root, Version::One);
    let frontmatter = serde_json::from_value::<Frontmatter>(root.to_json()).ok()?;
    Some(Command {
        frontmatter,
        members: member_spans(&root),
        run: run_block(run, runner, argv, argv_spans),
        body: span(body_start, bytes.len()),
    })
}

/// Stage 6 for a version 2 file: the frontmatter, the body, the Run block, a flow block's own
/// rules and the runner rules.
fn version_2(
    bytes: &[u8],
    layout: Layout,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<v2::Command> {
    let Layout {
        body_start, root, ..
    } = layout;
    let opening = span(0, 3);
    let validation = validate::validate(&root, opening, Version::Two);
    diagnostics.extend(validation.diagnostics);
    let body = body::scan(bytes, body_start, true);
    diagnostics.extend(body.diagnostics);
    let found = body.run?;
    let kind = match found.block {
        Block::Flow => Kind::Flow,
        Block::Process(_) if is_service(&root) => Kind::Service,
        Block::Process(_) => Kind::Work,
    };
    diagnostics.extend(validate::runner_rules(&root, opening, kind));
    let run = match found.block {
        Block::Process(runner) => {
            let (argv, argv_spans) = match runner {
                Runner::Argv => {
                    let (elements, argv_diagnostics) = argv::check(
                        bytes,
                        found.content_start,
                        found.content_end,
                        validation.declared.as_ref(),
                    );
                    diagnostics.extend(argv_diagnostics);
                    (
                        elements?,
                        argv::element_spans(bytes, found.content_start, found.content_end),
                    )
                }
                Runner::Bash => (Vec::new(), Vec::new()),
            };
            v2::Run::Process(run_block(found, runner, argv, argv_spans))
        }
        Block::Flow => v2::Run::Flow(flow_block(
            bytes,
            &found,
            validation.declared.as_ref(),
            diagnostics,
        )?),
    };
    if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        return None;
    }
    let root = validate::defined_members(&root, Version::Two);
    let frontmatter = serde_json::from_value::<v2::Frontmatter>(root.to_json()).ok()?;
    Some(v2::Command {
        frontmatter,
        kind,
        run,
        members: member_spans(&root),
        body: span(body_start, bytes.len()),
    })
}

/// Whether the frontmatter declares `lifetime: service`.
fn is_service(root: &Node) -> bool {
    let Value::Mapping(entries) = &root.value else {
        return false;
    };
    entries.iter().any(|entry| {
        entry.key == "lifetime" && matches!(&entry.value.value, Value::String(v) if v == "service")
    })
}

/// A flow block: its YAML, read in place from the content lines, then its own checks. The
/// block's YAML problem stops its checks, and only its checks.
fn flow_block(
    bytes: &[u8],
    found: &FoundRunBlock,
    declared: Option<&HashSet<String>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<v2::FlowBlock> {
    let root = match yaml::parse_nested(
        bytes,
        found.content_start,
        found.content_end,
        yaml::MAX_FLOW_DEPTH,
    ) {
        Ok(root) => root,
        Err(error) => {
            diagnostics.push(yaml_diagnostic(error, Text::Flow));
            return None;
        }
    };
    let problems = flow_check::check(&root, declared);
    let valid = !problems
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error);
    diagnostics.extend(problems);
    if !valid {
        return None;
    }
    Some(v2::FlowBlock {
        graph: flow_check::graph(&root)?,
        value: root.to_json(),
        canonical: flow_check::canonical_value(&root),
        span: span(found.content_start, found.content_end),
    })
}

fn member_spans(root: &Node) -> Vec<MemberSpan> {
    let Value::Mapping(entries) = &root.value else {
        return Vec::new();
    };
    entries
        .iter()
        .map(|entry| MemberSpan {
            key: entry.key.clone(),
            key_span: entry.key_span,
            value_span: entry.value.span,
            entries: match &entry.value.value {
                Value::Mapping(inner) => inner
                    .iter()
                    .map(|inner| (inner.key.clone(), inner.key_span))
                    .collect(),
                _ => Vec::new(),
            },
        })
        .collect()
}

fn run_block(
    found: FoundRunBlock,
    runner: Runner,
    argv: Vec<ArgvElement>,
    argv_spans: Vec<ByteSpan>,
) -> RunBlock {
    RunBlock {
        runner,
        source: found.source,
        span: span(found.content_start, found.content_end),
        argv,
        argv_spans,
    }
}

/// Which YAML text a stage 5 problem is in.
#[derive(Clone, Copy)]
enum Text {
    Frontmatter(Version),
    Flow,
}

fn yaml_message(code: DiagnosticCode, text: Text) -> &'static str {
    match (code, text) {
        (DiagnosticCode::LimitExceeded, Text::Frontmatter(Version::One)) => {
            "The frontmatter nests deeper than 8 levels."
        }
        (DiagnosticCode::LimitExceeded, Text::Frontmatter(Version::Two)) => {
            "The frontmatter nests deeper than 12 levels."
        }
        (DiagnosticCode::LimitExceeded, Text::Flow) => {
            "The flow block nests deeper than 16 levels."
        }
        (DiagnosticCode::YamlSyntax, Text::Flow) => "The flow block isn\u{2019}t valid YAML.",
        (code, _) => yaml_problem(code),
    }
}

fn yaml_problem(code: DiagnosticCode) -> &'static str {
    match code {
        DiagnosticCode::YamlSyntax => "The frontmatter isn\u{2019}t valid YAML.",
        DiagnosticCode::YamlUnsupported => {
            "The frontmatter uses YAML the format doesn\u{2019}t accept: directives, document markers, anchors, aliases, tags, merge keys, explicit or collection keys, indentation indicators, or escapes that produce U+0000 or a surrogate."
        }
        DiagnosticCode::YamlDuplicateKey => "This key repeats an earlier key of the same mapping.",
        DiagnosticCode::YamlAmbiguousScalar => {
            "This unquoted value is ambiguous in YAML; quote it to make it a string."
        }
        DiagnosticCode::YamlNumberOutOfRange => {
            "This number is outside the range the format accepts: integers within 9,007,199,254,740,991 and finite doubles."
        }
        _ => "The frontmatter can\u{2019}t be read.",
    }
}

/// The byte-order mark, ill-formed sequence, NUL or bare CR at the lowest offset.
pub(crate) fn encoding_problem(bytes: &[u8]) -> Option<Diagnostic> {
    let mut lowest: Option<(usize, usize)> = None;
    let mut consider = |start: usize, end: usize| {
        if lowest.is_none_or(|(low, _)| start < low) {
            lowest = Some((start, end));
        }
    };
    if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        consider(0, 3);
    }
    if let Err(utf8) = std::str::from_utf8(bytes) {
        let at = utf8.valid_up_to();
        consider(at, at + 1);
    }
    if let Some(nul) = bytes.iter().position(|&b| b == 0) {
        consider(nul, nul + 1);
    }
    if let Some(cr) = bytes
        .iter()
        .enumerate()
        .position(|(index, &b)| b == b'\r' && bytes.get(index + 1) != Some(&b'\n'))
    {
        consider(cr, cr + 1);
    }
    lowest.map(|(start, end)| {
        error(
            DiagnosticCode::EncodingInvalid,
            start,
            end,
            "The file must be UTF-8 with no byte-order mark, no NUL byte and no CR that isn\u{2019}t followed by LF.",
        )
    })
}

/// The frontmatter text bounds and the body start, or why the file has no frontmatter.
fn structure(bytes: &[u8]) -> Result<(usize, usize, usize), Diagnostic> {
    let (first_start, first_end) = line_bounds(bytes, 0);
    if bytes.get(first_start..first_end) != Some(b"---".as_slice()) {
        return Err(error(
            DiagnosticCode::FrontmatterInvalid,
            first_start,
            first_end,
            "A command file starts with a line holding exactly ---.",
        ));
    }
    let text_start = next_line_start(bytes, 0);
    let mut pos = text_start;
    while pos < bytes.len() {
        let (start, end) = line_bounds(bytes, pos);
        if bytes.get(start..end) == Some(b"---".as_slice()) {
            return Ok((text_start, start, next_line_start(bytes, start)));
        }
        pos = next_line_start(bytes, pos);
    }
    Err(error(
        DiagnosticCode::FrontmatterInvalid,
        0,
        3,
        "The frontmatter has no closing --- line.",
    ))
}

/// The version the frontmatter declares (`spec/format/parsing.md`, version detection): 1, or 2
/// when `two` is true; version 1 when no line declares one; otherwise the unsupported version.
fn declared_version(
    bytes: &[u8],
    text_start: usize,
    text_end: usize,
    two: bool,
) -> Result<Version, Diagnostic> {
    match version_line(bytes, text_start, text_end) {
        None => Ok(Version::One),
        Some((start, end)) => match bytes.get(start..end) {
            Some(b"1") => Ok(Version::One),
            Some(b"2") if two => Ok(Version::Two),
            _ => Err(error(
                DiagnosticCode::FormatVersionUnsupported,
                start,
                end,
                if two {
                    "Overcoil accepts format versions 1 and 2."
                } else {
                    "Overcoil accepts format version 1 only."
                },
            )),
        },
    }
}

/// The digits of the first `overcoil:` line, when that line is well formed.
fn version_line(bytes: &[u8], text_start: usize, text_end: usize) -> Option<(usize, usize)> {
    let mut pos = text_start;
    while pos < text_end {
        let (start, end) = line_bounds(bytes, pos);
        let content = bytes.get(start..end).unwrap_or(&[]);
        if let Some(rest) = content.strip_prefix(b"overcoil:") {
            let spaces = rest.iter().take_while(|&&b| b == b' ').count();
            let digits_start = start + b"overcoil:".len() + spaces;
            let digits = rest
                .get(spaces..)
                .unwrap_or(&[])
                .iter()
                .take_while(|&&b| b.is_ascii_digit())
                .count();
            let after = rest.get(spaces + digits..).unwrap_or(&[]);
            let trailing = after.iter().take_while(|&&b| b == b' ').count();
            let well_formed = digits > 0 && matches!(after.get(trailing), None | Some(b'#'));
            return well_formed.then_some((digits_start, digits_start + digits));
        }
        pos = next_line_start(bytes, pos);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_detection_reads_the_first_overcoil_line_only() {
        let text = b"---\novercoil: 1 # v\novercoil: 2\n---\n";
        assert_eq!(declared_version(text, 4, 34, false).unwrap(), Version::One);
        let text = b"---\nmetadata:\n  overcoil: 2\novercoil: 3\n---\n";
        let problem = declared_version(text, 4, 40, true).unwrap_err();
        assert_eq!(problem.span, span(38, 39));
        let text = b"---\novercoil: 2x\n---\n";
        assert_eq!(declared_version(text, 4, 17, false).unwrap(), Version::One);
        let text = b"---\novercoil:2\n---\n";
        let problem = declared_version(text, 4, 15, false).unwrap_err();
        assert_eq!(problem.span, span(13, 14));
        assert_eq!(declared_version(text, 4, 15, true).unwrap(), Version::Two);
        let text = b"---\novercoil: 02 # two\n---\n";
        assert!(declared_version(text, 4, 24, true).is_err());
    }

    #[test]
    fn encoding_reports_the_lowest_offset() {
        let problem = encoding_problem(b"ab\r\ncd\r\x00").unwrap();
        assert_eq!(problem.span, span(6, 7));
        let problem = encoding_problem(b"\xef\xbb\xbf\x00").unwrap();
        assert_eq!(problem.span, span(0, 3));
        let problem = encoding_problem(b"a\xffb\x00").unwrap();
        assert_eq!(problem.span, span(1, 2));
        assert!(encoding_problem("ok\r\n\u{1f600}".as_bytes()).is_none());
    }

    #[test]
    fn structure_finds_the_delimiters() {
        assert_eq!(structure(b"---\na: 1\n---\nbody").unwrap(), (4, 9, 13));
        assert_eq!(structure(b"---\r\na: 1\r\n---\r\n").unwrap(), (5, 11, 16));
        assert_eq!(structure(b"---\n---").unwrap(), (4, 4, 7));
        assert_eq!(structure(b"--- \n---\n").unwrap_err().span, span(0, 4));
        assert_eq!(
            structure(b"---\na: 1\n--- \n").unwrap_err().span,
            span(0, 3)
        );
    }
}
