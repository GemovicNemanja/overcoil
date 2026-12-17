//! `overcoil check <path>... [--examples <dir>]` and `overcoil format <path>`: offline
//! validation of command files of format version 1 or 2 through the `format` crate. A version 2
//! flow is then checked for composition against the valid files given with it, as the catalogue
//! checks it against the files it holds (`spec/format/composition.md`), and a valid file that
//! runs a process gets the `environment` area's findings (`spec/environment/checks.md`). With
//! `--examples`, the cases of one command's examples folder are read through the engine's example
//! reader against the file's declarations (`spec/results/examples.md`). Nothing here connects to
//! the runtime, reads the catalogue, a profile or the keychain, or executes anything, so it works
//! without a runtime and inside runs.

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use overcoil_catalogue::{Composition, Member};
use overcoil_engine::example::{
    self, CASE_FILE, Declarations, MAX_EXAMPLE_BYTES, holds_on_disk, is_case_name, is_real_dir,
    is_real_file,
};
use overcoil_engine::findings::{self, Finding};
use overcoil_engine::recipes::RegistryError;
use overcoil_format::{
    Command, Diagnostic as FormatDiagnostic, Document, DocumentCreation, ParsedDocument, Severity,
    locate, parse_document, parse_document_creation, remove_member, v2::Kind,
};
use overcoil_protocol::cli_output::{CheckResult, CheckedFile};
use overcoil_protocol::envelope::{Diagnostic, DiagnosticSeverity, ProtocolError};
use overcoil_runtime::spans;

use crate::document::Outcome;
use crate::{Streams, registry};

/// What checking one file found, every span located in the bytes as given.
pub(crate) struct Judged {
    /// The file the bytes make: creation content with the `id` inserted, any other bytes as
    /// they are.
    pub file: Vec<u8>,
    /// The `format` diagnostics, then a flow's composition diagnostics.
    pub diagnostics: Vec<FormatDiagnostic>,
    /// The `environment` area's findings for a valid file that runs a process.
    pub findings: Vec<Finding>,
    /// The file as the `format` module read it, when it found no error.
    pub document: Option<Document>,
}

impl Judged {
    /// Whether no diagnostic is an error. Findings are warnings and notes, so they never decide
    /// it, and a file the `format` module refused always has an error.
    pub fn is_valid(&self) -> bool {
        !self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }

    /// The command as version 1 writes its members, for a file that runs a process: a version
    /// 1 command, or a version 2 work command or service read the same way. None for a flow
    /// and for a file the `format` module refused.
    pub fn process(&self) -> Option<Command> {
        process(self.document.as_ref())
    }
}

fn process(document: Option<&Document>) -> Option<Command> {
    match document? {
        Document::V1(command) => Some((**command).clone()),
        Document::V2(command) => command.version_1(),
    }
}

/// The composition the valid files make, each file once, as a catalogue holding exactly those
/// files would make it. A file is known by its identity, so two paths that name one file, such
/// as `base.md` and `./base.md`, add it once, under the first source given for it.
fn composition<'a>(
    files: impl IntoIterator<Item = (PathBuf, &'a str, &'a ParsedDocument)>,
) -> Composition {
    let mut seen = BTreeSet::new();
    let members = files
        .into_iter()
        .filter(|(identity, _, _)| seen.insert(identity.clone()))
        .filter_map(|(_, source, parsed)| {
            Some(Member {
                root: String::new(),
                path: source.to_owned(),
                document: parsed.document.clone()?,
            })
        })
        .collect();
    Composition::new(members)
}

/// Checks one file against a composition: `diagnostics` are the `format` diagnostics already
/// located in `given`, and what composition and the scan report on `file` is located there too.
fn judge(
    given: &[u8],
    file: Vec<u8>,
    parsed: ParsedDocument,
    mut diagnostics: Vec<FormatDiagnostic>,
    composition: &Composition,
) -> Result<Judged, RegistryError> {
    if let Some(Document::V2(command)) = &parsed.document {
        diagnostics.extend(composition.check(command).into_iter().map(|mut found| {
            found.span = locate(given, &file, found.span);
            found
        }));
    }
    // The scan needs the parsed Run block, so it runs only on a valid file, and its findings
    // come after every other diagnostic.
    let findings = match process(parsed.document.as_ref()) {
        Some(command) => findings::scan(&file, &command)?
            .into_iter()
            .map(|mut finding| {
                finding.span = locate(given, &file, finding.span);
                finding
            })
            .collect(),
        None => Vec::new(),
    };
    Ok(Judged {
        file,
        diagnostics,
        findings,
        document: parsed.document,
    })
}

/// The composition a catalogue holding `others` makes once the judged file is in it: the
/// judged file replaces any other that claims its ID, as a write replaces its command's file.
fn beside(parsed: &ParsedDocument, others: Vec<Member>) -> Composition {
    let mut members = others;
    if let Some(document) = &parsed.document {
        let judged = Member {
            root: String::new(),
            path: String::new(),
            document: document.clone(),
        };
        members.retain(|member| member.id() != judged.id());
        members.push(judged);
    }
    Composition::new(members)
}

/// Checks one file composed with `others`, valid files of any command but its own, as `check`
/// composes the files it is given together. With none, a flow resolves no child but itself, as
/// `format` checks what it is given.
pub(crate) fn judge_file_among(bytes: &[u8], others: Vec<Member>) -> Result<Judged, RegistryError> {
    let parsed = parse_document(bytes);
    let composition = beside(&parsed, others);
    let diagnostics = parsed.diagnostics.clone();
    judge(bytes, bytes.to_vec(), parsed, diagnostics, &composition)
}

/// Checks creation content as the file it becomes, judged with [`PLACEHOLDER_ID`]
/// (`spec/format/parsing.md`, creation content), composed with `others` as [`judge_file_among`]
/// composes a file. None for content that holds an `id`.
pub(crate) fn judge_creation_among(
    content: &[u8],
    others: Vec<Member>,
) -> Option<Result<Judged, RegistryError>> {
    match parse_document_creation(content, PLACEHOLDER_ID) {
        DocumentCreation::IdPresent => None,
        DocumentCreation::Parsed {
            file,
            parsed,
            diagnostics,
        } => {
            let composition = beside(&parsed, others);
            Some(judge(content, file, *parsed, diagnostics, &composition))
        }
    }
}

/// Checks every path, in order, composing every valid one together, then, with an examples
/// folder, each of its cases against the one command file. `-` reads one file from stdin. A path
/// that can't be read is a usage error, and nothing is reported for any path.
pub fn run(paths: &[String], examples: Option<&str>, stdin: &mut dyn Read) -> Outcome {
    let mut read = Vec::with_capacity(paths.len());
    let mut stdin_read = false;
    for path in paths {
        let bytes = if path == "-" {
            if stdin_read {
                return Outcome::error(
                    "check",
                    registry::error(
                        "usage_error",
                        "- reads one file from stdin and may be given once.",
                        None,
                        json!({"argument": "-"}),
                    ),
                );
            }
            stdin_read = true;
            let mut bytes = Vec::new();
            match stdin.read_to_end(&mut bytes) {
                Ok(_) => bytes,
                Err(error) => return Outcome::error("check", unreadable(path, &error)),
            }
        } else {
            match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) => return Outcome::error("check", unreadable(path, &error)),
            }
        };
        let parsed = parse_document(&bytes);
        read.push((identity(path), path.as_str(), bytes, parsed));
    }
    let composition = composition(
        read.iter()
            .map(|(identity, source, _, parsed)| (identity.clone(), *source, parsed)),
    );
    let mut files = Vec::with_capacity(read.len());
    let mut document = None;
    for (_, source, bytes, parsed) in read {
        let diagnostics = parsed.diagnostics.clone();
        let judged = match judge(&bytes, bytes.clone(), parsed, diagnostics, &composition) {
            Ok(judged) => judged,
            Err(error) => return Outcome::error("check", scan_failed(&error)),
        };
        files.push(checked(source, &bytes, &judged));
        document = judged.document;
    }
    if let Some(folder) = examples {
        let params;
        let declarations = match &document {
            Some(Document::V1(command)) => {
                params = command.frontmatter.params.clone().unwrap_or_default();
                Some(Declarations::Version1(&params))
            }
            // `example.put` refuses a service's cases, since no verification runs a service
            // (`spec/protocol/operations.md`, command references), so none is read here either.
            Some(Document::V2(command)) if command.kind == Kind::Service => {
                return Outcome::error(
                    "check",
                    unusable(
                        folder,
                        "holds cases for a service, which keeps no saved examples, since no \
                         verification runs a service",
                    ),
                );
            }
            Some(Document::V2(command)) => Some(Declarations::Version2(command)),
            None => None,
        };
        match check_examples(folder, declarations) {
            Ok(cases) => files.extend(cases),
            Err(error) => return Outcome::error("check", error),
        }
    }
    match serde_json::to_value(CheckResult { files }) {
        Ok(Value::Object(map)) => Outcome::ok("check", map),
        _ => Outcome::error(
            "check",
            registry::simple("internal_error", "The check result couldn't be serialized."),
        ),
    }
}

/// What `check` reports for a judged file, each span naming `source` and located in `given`.
fn checked(source: &str, given: &[u8], judged: &Judged) -> CheckedFile {
    let mut diagnostics: Vec<Diagnostic> = judged
        .diagnostics
        .iter()
        .map(|found| spans::diagnostic(source, given, found))
        .collect();
    diagnostics.extend(
        judged
            .findings
            .iter()
            .map(|finding| spans::finding(source, given, finding.clone())),
    );
    CheckedFile {
        source: source.to_owned(),
        valid: judged.is_valid(),
        diagnostics,
    }
}

/// What a path given to `check` is known by: the file it names, whatever spelling names it,
/// and `-` for stdin. A path that was read always resolves; the spelling stands in otherwise.
fn identity(path: &str) -> PathBuf {
    if path == "-" {
        return PathBuf::from(path);
    }
    std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path))
}

fn scan_failed(error: &RegistryError) -> Box<ProtocolError> {
    registry::simple("internal_error", format!("{error}."))
}

/// The cases of an examples folder, by name, each read through every stage of
/// `spec/results/examples.md` but Stubs and Verifier, which need the catalogue: against the
/// command file's declarations when the `format` module read it without an error, and with the
/// stages that need only the file when it didn't. Each case is reported as the file
/// `<folder>/<case>/example.json`, with the diagnostics the reader gives, which name a member of
/// the case rather than a span. A folder that isn't a directory, a subdirectory whose name isn't
/// a case name, and a case without a regular `example.json` are usage errors, as a command path
/// that can't be read is: the runtime would list none of them as a case, so nothing is reported
/// for the folder.
fn check_examples(
    folder: &str,
    declarations: Option<Declarations<'_>>,
) -> Result<Vec<CheckedFile>, Box<ProtocolError>> {
    let dir = Path::new(folder);
    if !is_real_dir(dir) {
        return Err(unusable(folder, "isn't a directory"));
    }
    let mut cases: Vec<(String, PathBuf)> = Vec::new();
    let children = std::fs::read_dir(dir).map_err(|error| unreadable(folder, &error))?;
    for child in children {
        let child = child.map_err(|error| unreadable(folder, &error))?;
        let path = child.path();
        let name = child.file_name().to_string_lossy().into_owned();
        if !is_real_dir(&path) {
            continue;
        }
        if !is_case_name(&name) {
            return Err(unusable(
                folder,
                &format!("holds {name}, which isn't a case name"),
            ));
        }
        cases.push((name, path));
    }
    cases.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut files = Vec::with_capacity(cases.len());
    for (name, case) in cases {
        let file = case.join(CASE_FILE);
        let source = format!("{folder}/{name}/{CASE_FILE}");
        if !is_real_file(&file) {
            return Err(unusable(&source, "isn't a regular file"));
        }
        // The size stage needs to know only that the limit is passed, so one byte past it is
        // all that's read.
        let mut bytes = Vec::new();
        std::fs::File::open(&file)
            .and_then(|opened| {
                opened
                    .take(MAX_EXAMPLE_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|error| unreadable(&source, &error))?;
        let reading = match declarations {
            Some(declarations) => example::read_inputs(&bytes, declarations, &|relative, kind| {
                holds_on_disk(&case, relative, kind)
            }),
            None => example::parse(&bytes),
        };
        files.push(CheckedFile {
            source,
            valid: reading.is_valid(),
            diagnostics: reading
                .diagnostics
                .iter()
                .map(|d| Diagnostic {
                    code: d.code.as_str().to_owned(),
                    severity: d.severity.into(),
                    message: d
                        .message
                        .clone()
                        .unwrap_or_else(|| d.code.message().to_owned()),
                    field: d.field.clone(),
                    spans: Vec::new(),
                })
                .collect(),
        });
    }
    Ok(files)
}

fn unusable(path: &str, why: &str) -> Box<ProtocolError> {
    registry::error(
        "usage_error",
        format!("{path} {why}."),
        None,
        json!({"argument": path}),
    )
}

/// `overcoil format <path>`: the path's `format_result`.
pub fn format(path: &str) -> Outcome {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => return Outcome::error("format", unreadable(path, &error)),
    };
    match format_result(path, &bytes) {
        Ok(result) => Outcome::ok("format", result),
        Err(error) => Outcome::error("format", error),
    }
}

/// What a reader with a session holds beside the content it judges: the valid files of the
/// commands a flow names, read from the catalogue, and the names of the slots the runtime holds,
/// which decide `secret_slot_missing`. `check` and `format` hold neither.
#[derive(Debug, Clone, Default)]
pub struct Beside {
    pub others: Vec<Member>,
    pub slots: Option<BTreeSet<String>>,
}

impl Beside {
    /// Adds a `secret_slot_missing` for each slot the file names that the runtime doesn't hold,
    /// located in `given`, after the findings, when the slots are known.
    fn add_slot_warnings(&self, given: &[u8], judged: &mut Judged) {
        let (Some(slots), Some(command)) = (&self.slots, judged.process()) else {
            return;
        };
        let file = judged.file.clone();
        judged.findings.extend(
            overcoil_engine::slots::missing(&command, &|slot| slots.contains(slot))
                .into_iter()
                .map(|mut finding| {
                    finding.span = locate(given, &file, finding.span);
                    finding
                }),
        );
    }
}

/// The `format_result` for content: what `check` reports for it alone, and its canonical text
/// when it is valid, which is what `format` writes (`spec/protocol/cli-output.schema.json`).
pub fn format_result(source: &str, bytes: &[u8]) -> Result<Map<String, Value>, Box<ProtocolError>> {
    format_result_beside(source, bytes, &Beside::default())
}

/// The `format_result` for content as [`format_result`] gives it, composed with what `beside`
/// holds, as `command_validate` judges content in a session.
pub fn format_result_beside(
    source: &str,
    bytes: &[u8],
    beside: &Beside,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let mut judged =
        judge_file_among(bytes, beside.others.clone()).map_err(|error| scan_failed(&error))?;
    beside.add_slot_warnings(bytes, &mut judged);
    let content = match &judged.document {
        Some(Document::V1(command)) => canonical_text(bytes, command),
        Some(Document::V2(_)) => as_given(bytes),
        None => None,
    };
    Ok(format_map(source, bytes, &judged, content))
}

fn format_map(
    source: &str,
    given: &[u8],
    judged: &Judged,
    content: Option<String>,
) -> Map<String, Value> {
    let checked = checked(source, given, judged);
    json!({
        "source": checked.source,
        "valid": checked.valid,
        "diagnostics": checked.diagnostics,
        "content": if checked.valid { content } else { None },
    })
    .as_object()
    .cloned()
    .unwrap_or_default()
}

/// The ID creation content is judged with. It never reaches a file: the runtime generates the
/// real one when it creates the command, and the canonical text leaves it out.
pub(crate) const PLACEHOLDER_ID: &str = "00000000-0000-4000-8000-000000000000";

/// The `format_result` for creation content, what `proposal.create` accepts
/// (`spec/format/parsing.md`, creation content): the diagnostics and findings of the file it
/// becomes, checked alone and located in the content, and the canonical text without the `id`
/// when it is valid. Content that holds an `id` is refused as `proposal.create` refuses it.
pub fn creation_result(
    source: &str,
    content: &[u8],
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    creation_result_beside(source, content, &Beside::default())
}

/// The `format_result` for creation content as [`creation_result`] gives it, composed with what
/// `beside` holds.
pub fn creation_result_beside(
    source: &str,
    content: &[u8],
    beside: &Beside,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let Some(judged) = judge_creation_among(content, beside.others.clone()) else {
        return Err(registry::error(
            "invalid_params",
            "Creation content has no id: the runtime generates it when it creates the command.",
            Some("/params/content"),
            json!({"reason": "id_present"}),
        ));
    };
    let mut judged = judged.map_err(|error| scan_failed(&error))?;
    beside.add_slot_warnings(content, &mut judged);
    let canonical = match &judged.document {
        Some(Document::V1(command)) => canonical_text(&judged.file, command)
            .and_then(|text| remove_member(text.as_bytes(), "id").ok())
            .and_then(|bytes| String::from_utf8(bytes).ok()),
        Some(Document::V2(_)) => as_given(content),
        None => None,
    };
    Ok(format_map(source, content, &judged, canonical))
}

/// The canonical text of a valid version 1 file: what `format` writes.
fn canonical_text(bytes: &[u8], command: &Command) -> Option<String> {
    let start = usize::try_from(command.body.start).ok()?;
    let end = usize::try_from(command.body.end).ok()?;
    let body = bytes.get(start..end)?;
    let body = std::str::from_utf8(body).ok()?;
    Some(overcoil_format::serialize(&command.frontmatter, body))
}

/// The canonical text of a valid version 2 file, whose format defines no serialization: the
/// bytes as given (`spec/protocol/cli.md`, offline commands).
fn as_given(bytes: &[u8]) -> Option<String> {
    String::from_utf8(bytes.to_vec()).ok()
}

fn unreadable(path: &str, error: &io::Error) -> Box<ProtocolError> {
    registry::error(
        "usage_error",
        format!("{path}: {error}."),
        None,
        json!({"argument": path}),
    )
}

/// One line per diagnostic, `source:line:column: severity code: message`, with the member the
/// diagnostic names in place of `line:column` when it has no span and neither when it names no
/// member, then the file's counts; `source: ok` for a file without any.
fn write_file(source: &str, diagnostics: &[Diagnostic], out: &mut dyn io::Write) -> io::Result<()> {
    if diagnostics.is_empty() {
        return writeln!(out, "{source}: ok");
    }
    for diagnostic in diagnostics {
        let position = diagnostic
            .spans
            .first()
            .map(|span| format!(":{}:{}", span.start.line, span.start.column))
            .or_else(|| diagnostic.field.as_ref().map(|field| format!(":{field}")))
            .unwrap_or_default();
        writeln!(
            out,
            "{source}{position}: {} {}: {}",
            diagnostic.severity.as_str(),
            diagnostic.code,
            diagnostic.message
        )?;
    }
    let count = |severity: DiagnosticSeverity| {
        diagnostics
            .iter()
            .filter(|d| d.severity == severity)
            .count()
    };
    let notes = count(DiagnosticSeverity::Note);
    let mut summary = format!(
        "{source}: {} error(s), {} warning(s)",
        count(DiagnosticSeverity::Error),
        count(DiagnosticSeverity::Warning)
    );
    if notes > 0 {
        summary.push_str(&format!(", {notes} note(s)"));
    }
    writeln!(out, "{summary}")
}

/// `check` in human mode: each file's lines on stdout.
pub fn render(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let files: CheckResult = match serde_json::from_value(Value::Object(result.clone())) {
        Ok(result) => result,
        Err(_) => return Ok(()),
    };
    for file in &files.files {
        write_file(&file.source, &file.diagnostics, streams.stdout)?;
    }
    Ok(())
}

/// `format` in human mode: the canonical text on stdout byte for byte when the file is valid,
/// nothing there when it isn't, and any diagnostic's lines on stderr either way.
pub fn render_format(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let Ok(file) = serde_json::from_value::<CheckedFile>(json!({
        "source": result.get("source"),
        "valid": result.get("valid"),
        "diagnostics": result.get("diagnostics"),
    })) else {
        return Ok(());
    };
    if !file.diagnostics.is_empty() {
        write_file(&file.source, &file.diagnostics, streams.stderr)?;
    }
    if let Some(content) = result.get("content").and_then(Value::as_str) {
        streams.stdout.write_all(content.as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "a1a1a1a1-0000-4000-8000-000000000001";

    fn member(text: &str) -> Member {
        Member {
            root: String::new(),
            path: String::new(),
            document: parse_document(text.as_bytes()).document.unwrap(),
        }
    }

    fn errors(judged: &Judged) -> Vec<&str> {
        judged
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .map(|diagnostic| diagnostic.code.as_str())
            .collect()
    }

    /// The judged file replaces an earlier file of its own command among the others, so a flow
    /// that names itself is a cycle rather than a child two files claim.
    #[test]
    fn a_judged_file_replaces_the_other_file_of_its_command() {
        let earlier = member(&format!(
            "---\novercoil: 2\nid: \"{ID}\"\nname: looped\ntitle: looped\nrisk: low\ncwd: /tmp\n---\n\n# looped\n\n## Run\n\n```argv\n[\"true\"]\n```\n"
        ));
        let flow = format!(
            "---\novercoil: 2\nid: \"{ID}\"\nname: looped\ntitle: looped\nrisk: low\ntimeout_seconds: 600\n---\n\n# looped\n\n## Run\n\n```flow\nsteps:\n  - {{id: again, flow: {{id: \"{ID}\"}}}}\n```\n"
        );
        let judged = judge_file_among(flow.as_bytes(), vec![earlier]).unwrap();
        assert_eq!(errors(&judged), ["flow_cycle"]);
    }

    /// Creation content is composed with the others: a flow whose child is among them resolves
    /// it, and the same content alone does not.
    #[test]
    fn creation_content_is_composed_with_the_other_files() {
        let child = "a1a1a1a1-0000-4000-8000-000000000002";
        let others = vec![member(&format!(
            "---\novercoil: 2\nid: \"{child}\"\nname: child\ntitle: child\nrisk: low\ncwd: /tmp\n---\n\n# child\n\n## Run\n\n```argv\n[\"true\"]\n```\n"
        ))];
        let flow = format!(
            "---\novercoil: 2\nname: parent\ntitle: parent\nrisk: low\ntimeout_seconds: 600\n---\n\n# parent\n\n## Run\n\n```flow\nsteps:\n  - {{id: run, command: {{id: \"{child}\"}}}}\n```\n"
        );
        let composed = judge_creation_among(flow.as_bytes(), others)
            .unwrap()
            .unwrap();
        assert!(composed.is_valid(), "{:?}", composed.diagnostics);
        let alone = judge_creation_among(flow.as_bytes(), Vec::new())
            .unwrap()
            .unwrap();
        assert_eq!(errors(&alone), ["child_unresolved"]);
    }
}
