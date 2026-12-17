//! The result file a command may write, in any of its three versions:
//! `spec/results/result.schema.json`, `result-2.schema.json` and `result-3.schema.json`, read in
//! the stages of `spec/results/result-file.md`.
//!
//! One type serves both forms each schema defines, in every version. Read leniently, it is the
//! file as a command wrote it, with members its version doesn't define ignored. Serialized, it
//! is the normalized result of the file's own version: every member that version defines
//! present, with the schema's defaults where the file said nothing, so a version 1 result has
//! no `links`, versions 2 and 3 always have them, and only version 3 has `outputs`. [`read`] is
//! the reader the runtime uses: it applies every rule, redacts, and returns the normalized
//! result only for a valid file.

use std::fs;
use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use overcoil_format::v2::ValueSchema;
use overcoil_format::{Severity, is_link_url, string_enum};

use crate::deliverable::{self, Resolution};
use crate::diagnostic::{ResultsDiagnostic, ResultsDiagnosticCode};
use crate::json::{self, Node};
use crate::locations::Reach;
use crate::redact::Redaction;
use crate::values;

/// The result file versions this crate reads, carried in `overcoil_result`. Each file is read
/// and normalized under its own version; nothing converts one into another.
pub const RESULT_VERSIONS: [u32; 3] = [1, LINKS_VERSION, OUTPUTS_VERSION];

/// The version that adds `links`.
pub const LINKS_VERSION: u32 = 2;

/// The version that adds `outputs`.
pub const OUTPUTS_VERSION: u32 = 3;

string_enum! {
    /// The routine's own verdict on its task, which says nothing about how the process exited.
    pub enum ResultStatus {
        Complete = "complete",
        Incomplete = "incomplete",
        Failed = "failed",
    }
}

/// A result file. Every value is routine-reported; nothing here is an engine-observed fact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResultFile {
    pub overcoil_result: u32,
    pub status: ResultStatus,
    /// One line for a person, in the routine's words.
    #[serde(default)]
    pub summary: String,
    /// Files the routine claims it produced.
    #[serde(default)]
    pub deliverables: Vec<Deliverable>,
    /// Checks the routine says it made: statements, never engine-resolved facts.
    #[serde(default)]
    pub checks: Vec<Check>,
    /// Routine-defined JSON, such as an agent's output. Null when the file said nothing.
    #[serde(default)]
    pub findings: Value,
    /// Web pages the routine points the person at, in the order it wrote them. From version 2:
    /// none in a version 1 result, and in a later one every link whose URL passed the form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<Link>>,
    /// The typed values the routine reports. Version 3 only: none in a version 1 or 2 result, and
    /// in a version 3 one the outputs the Outputs stage accepted, which are an object, or JSON
    /// null when it accepted none.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub outputs: Option<Value>,
}

/// A member that is present, null included, which a plain `Option` would read as absent.
fn present<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

impl ResultFile {
    /// Whether the routine flags findings: `findings` is anything but null, `[]` or `{}`
    /// (`spec/results/result-file.md`, Flagged findings). What they say is the routine's claim,
    /// never read here.
    pub fn flags_findings(&self) -> bool {
        match &self.findings {
            Value::Null => false,
            Value::Array(items) => !items.is_empty(),
            Value::Object(members) => !members.is_empty(),
            _ => true,
        }
    }

    /// The outputs the Outputs stage accepted, which a flow's bindings, conditions and polls
    /// read: none in a version 1 or 2 result, or when the stage accepted none.
    pub fn accepted_outputs(&self) -> Option<&serde_json::Map<String, Value>> {
        self.outputs.as_ref().and_then(Value::as_object)
    }
}

/// A file the routine claims it produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deliverable {
    /// Relative to the run's artifact directory, or absolute inside a registered output folder.
    pub path: String,
    #[serde(default)]
    pub label: String,
}

/// A web page the routine points the person at. Both members are the routine's statements: the
/// engine checks only that the URL has the form of a link's URL, never what is behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// What the link is, in the routine's words.
    pub label: String,
    /// An `https` URL in the form `overcoil_format::is_link_url` accepts, kept as written.
    pub url: String,
}

/// A check the routine says it made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    #[serde(default)]
    pub evidence: String,
}

string_enum! {
    /// What was at the result path when the runtime read it: the protocol's `result_file`.
    pub enum ResultFileState {
        Valid = "valid",
        Invalid = "invalid",
        Missing = "missing",
    }
}

/// The most bytes a result file may hold (`spec/results/result-file.md`).
pub const MAX_RESULT_BYTES: usize = 1_048_576;
/// The deepest nesting a result file may hold, counting the top-level object as one.
pub const MAX_RESULT_DEPTH: usize = 64;
/// The longest `summary`, in Unicode scalar values.
pub const MAX_SUMMARY: usize = 4096;
/// The most deliverables a file may list.
pub const MAX_DELIVERABLES: usize = 64;
/// The longest deliverable `path`, in Unicode scalar values.
pub const MAX_DELIVERABLE_PATH: usize = 1024;
/// The longest deliverable `label`.
pub const MAX_LABEL: usize = 200;
/// The most checks a file may list.
pub const MAX_CHECKS: usize = 256;
/// The longest check `name`.
pub const MAX_CHECK_NAME: usize = 200;
/// The longest check `evidence`.
pub const MAX_EVIDENCE: usize = 2000;
/// The most links a version 2 file may list.
pub const MAX_LINKS: usize = 16;
/// The longest link `label`.
pub const MAX_LINK_LABEL: usize = 100;
/// The longest link `url`.
pub const MAX_LINK_URL: usize = 2048;

/// Everything reading one run's result file established.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub state: ResultFileState,
    /// The normalized, redacted result, for a valid file only.
    pub result: Option<ResultFile>,
    /// Every diagnostic, in the order the stages and members give.
    pub diagnostics: Vec<ResultsDiagnostic>,
    /// Whether the run's command declares `outputs`, which decides the task outcome's status.
    pub declares_outputs: bool,
}

impl Reading {
    /// The status of the run's task outcome (`spec/results/result-file.md`, What a client
    /// sees): the valid file's `status`, or none without one. For a command that declares
    /// `outputs` it is `failed` whenever the run has no accepted outputs, and the normalized
    /// result keeps the routine's own `status` beside it.
    pub fn task_status(&self) -> Option<ResultStatus> {
        if self.outputs_accepted() == Some(false) {
            return Some(ResultStatus::Failed);
        }
        self.result.as_ref().map(|result| result.status)
    }

    /// For a command that declares `outputs`, whether the run has accepted outputs, which the
    /// task outcome reports beside its status; none for a command that declares none.
    pub fn outputs_accepted(&self) -> Option<bool> {
        self.declares_outputs.then(|| {
            self.result
                .as_ref()
                .and_then(ResultFile::accepted_outputs)
                .is_some()
        })
    }
}

/// Whether a run had to leave a result: a command with at least one saved example case, and
/// every verification or verifier run, must (`spec/results/result-file.md`, Presence). A command
/// that declares `outputs` must too, which [`read`] decides from the declaration it is handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requirement {
    Optional,
    Required,
}

/// Reads the bytes at the result path: opened without following a symbolic link and without
/// waiting on a pipe, and only when a regular file is there, at most one byte past
/// [`MAX_RESULT_BYTES`]. Anything else at the path, or nothing, or a file that can't be read, is
/// no result.
pub fn read_file(path: &Path) -> Option<Vec<u8>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_RESULT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// Every stage of `spec/results/result-file.md` for one run: presence, then the bytes, then the
/// deliverables against the run's artifact directory and the registered output folders, then
/// each link's URL, removing every link refused, then the outputs against `outputs`, the value
/// schema the run's command declares, or none. The file's strings, member names included, are
/// redacted of the run's known values before any stage reads them, so neither the result nor a
/// diagnostic's pointer can carry one, and outputs that redaction changed are refused.
pub fn read(
    found: Option<&[u8]>,
    requirement: Requirement,
    redaction: &Redaction,
    artifact_dir: &Path,
    output_folders: &[PathBuf],
    reach: &Reach,
    outputs: Option<&ValueSchema>,
) -> Reading {
    let declares_outputs = outputs.is_some();
    let Some(bytes) = found else {
        let required = requirement == Requirement::Required || declares_outputs;
        return Reading {
            state: ResultFileState::Missing,
            result: None,
            diagnostics: if required {
                vec![error(ResultsDiagnosticCode::ResultMissing, None)]
            } else {
                Vec::new()
            },
            declares_outputs,
        };
    };
    let (result, mut diagnostics, written) = stages(bytes, redaction);
    match result {
        Some(mut result) => {
            diagnostics.extend(check_deliverables(
                &result,
                artifact_dir,
                output_folders,
                reach,
            ));
            diagnostics.extend(check_links(&mut result));
            diagnostics.extend(check_outputs(&mut result, written, outputs));
            Reading {
                state: ResultFileState::Valid,
                result: Some(result),
                diagnostics,
                declares_outputs,
            }
        }
        None => Reading {
            state: ResultFileState::Invalid,
            result: None,
            diagnostics,
            declares_outputs,
        },
    }
}

/// The stages that need only the bytes, Size to Shape. Returns the normalized result when no
/// stage reported an error, and the diagnostics, warnings included, either way. A version 3
/// result's `outputs` is null here, since only the Outputs stage, which [`read`] runs against a
/// declaration, accepts any.
pub fn parse(bytes: &[u8], redaction: &Redaction) -> (Option<ResultFile>, Vec<ResultsDiagnostic>) {
    let (result, diagnostics, _) = stages(bytes, redaction);
    (result, diagnostics)
}

/// A version 3 file's `outputs` member as the Shape stage leaves it for the Outputs stage: its
/// value as written, redacted, with members in the file's order, and where redaction first
/// changed it.
struct Written {
    node: Node,
    redacted_at: Option<String>,
}

/// Size to Shape, with what the Outputs stage reads.
fn stages(
    bytes: &[u8],
    redaction: &Redaction,
) -> (Option<ResultFile>, Vec<ResultsDiagnostic>, Option<Written>) {
    let fail = |code| (None, vec![error(code, None)], None);
    if bytes.len() > MAX_RESULT_BYTES {
        return fail(ResultsDiagnosticCode::ResultTooLarge);
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return fail(ResultsDiagnosticCode::ResultEncodingInvalid);
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return fail(ResultsDiagnosticCode::ResultEncodingInvalid);
    };
    let Ok(Node::Object(members)) = json::parse(text, MAX_RESULT_DEPTH) else {
        return fail(ResultsDiagnosticCode::ResultJsonInvalid);
    };
    // Each top-level member is redacted on its own, so the first change inside `outputs` is
    // known to the Outputs stage.
    let mut outputs_redacted_at = None;
    let members: Vec<(String, Node)> = members
        .into_iter()
        .map(|(name, value)| {
            let name = redaction.redact_text(&name);
            let mut changed = None;
            let value = values::redact(value, redaction, &json::child("", &name), &mut changed);
            if name == "outputs" {
                outputs_redacted_at = changed;
            }
            (name, value)
        })
        .collect();

    // Document: the depth rule, then the number rule, each in member order.
    let mut diagnostics = Vec::new();
    for (name, value) in &members {
        let at = json::child("", name);
        if json::too_deep(value) {
            diagnostics.push(error(ResultsDiagnosticCode::ResultDepthExceeded, Some(at)));
            continue;
        }
        let mut numbers = Vec::new();
        json::unsupported_numbers(value, &at, &mut numbers);
        diagnostics.extend(
            numbers
                .into_iter()
                .map(|at| error(ResultsDiagnosticCode::ResultNumberUnsupported, Some(at))),
        );
    }
    if !diagnostics.is_empty() {
        return (None, diagnostics, None);
    }

    // Version.
    let version = match members.iter().find(|(name, _)| name == "overcoil_result") {
        None => return fail(ResultsDiagnosticCode::ResultVersionMissing),
        Some((_, Node::Number(Some(number)))) => RESULT_VERSIONS
            .into_iter()
            .find(|version| i64::from(*version) == *number),
        Some(_) => None,
    };
    let version = match version {
        Some(version) => version,
        None => {
            return (
                None,
                vec![error(
                    ResultsDiagnosticCode::ResultVersionUnsupported,
                    Some("/overcoil_result".to_owned()),
                )],
                None,
            );
        }
    };

    // Shape.
    let mut shape = Shape::default();
    let normalized = shape.file(version, &members);
    let valid = !shape.failed;
    let result = normalized
        .filter(|_| valid)
        .and_then(|value| serde_json::from_value::<ResultFile>(value).ok());
    let written = (version >= OUTPUTS_VERSION)
        .then(|| members.into_iter().find(|(name, _)| name == "outputs"))
        .flatten()
        .map(|(_, node)| Written {
            node,
            redacted_at: outputs_redacted_at,
        });
    (result, shape.diagnostics, written)
}

/// The Outputs stage (`spec/results/result-file.md`, Outputs) over a valid result: the first
/// rule that fails is the only one reported, and outputs that fail are refused on their own, so
/// the result keeps `outputs` null and stays valid. A version 1 or 2 result carries no outputs,
/// so a command that declares them finds them missing, unless the routine states it failed.
fn check_outputs(
    result: &mut ResultFile,
    written: Option<Written>,
    declared: Option<&ValueSchema>,
) -> Vec<ResultsDiagnostic> {
    let at = "/outputs";
    let written = written.filter(|written| written.node != Node::Null);
    let Some(schema) = declared else {
        return match written {
            Some(_) => vec![warning(
                ResultsDiagnosticCode::OutputsUndeclared,
                Some(at.to_owned()),
            )],
            None => Vec::new(),
        };
    };
    let Some(written) = written else {
        // A routine that states it failed owes no outputs: its task outcome is failed already.
        if result.status == ResultStatus::Failed {
            return Vec::new();
        }
        return vec![error(
            ResultsDiagnosticCode::OutputsMissing,
            Some(at.to_owned()),
        )];
    };
    if let Some(changed) = written.redacted_at {
        return vec![error(ResultsDiagnosticCode::OutputsRedacted, Some(changed))];
    }
    if let Some(invalid) = values::first_invalid(schema, &written.node, at) {
        return vec![error(ResultsDiagnosticCode::OutputsInvalid, Some(invalid))];
    }
    result.outputs = Some(json::to_value(&written.node));
    Vec::new()
}

/// The Links stage, from version 2: each link whose URL doesn't have the form of a link's URL is
/// refused on its own with `link_url_invalid` at its index as the file wrote it, and removed
/// from the result, which stays valid. A version 1 result has no links to check.
pub fn check_links(result: &mut ResultFile) -> Vec<ResultsDiagnostic> {
    let Some(links) = result.links.take() else {
        return Vec::new();
    };
    let mut diagnostics = Vec::new();
    let mut kept = Vec::with_capacity(links.len());
    for (index, link) in links.into_iter().enumerate() {
        if is_link_url(&link.url) {
            kept.push(link);
        } else {
            diagnostics.push(error(
                ResultsDiagnosticCode::LinkUrlInvalid,
                Some(format!("/links/{index}/url")),
            ));
        }
    }
    result.links = Some(kept);
    diagnostics
}

/// The Deliverables stage: each deliverable of a valid result against the run's directories.
pub fn check_deliverables(
    result: &ResultFile,
    artifact_dir: &Path,
    output_folders: &[PathBuf],
    reach: &Reach,
) -> Vec<ResultsDiagnostic> {
    result
        .deliverables
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let at = Some(format!("/deliverables/{index}/path"));
            match deliverable::resolve(&item.path, artifact_dir, output_folders, reach) {
                Resolution::Resolved(_) => None,
                Resolution::Protected(_) => {
                    Some(warning(ResultsDiagnosticCode::DeliverableProtected, at))
                }
                Resolution::Unresolved(_) => {
                    Some(warning(ResultsDiagnosticCode::DeliverableUnresolved, at))
                }
                Resolution::Refused(code) => Some(error(code, at)),
            }
        })
        .collect()
}

fn diagnostic(
    code: ResultsDiagnosticCode,
    severity: Severity,
    field: Option<String>,
) -> ResultsDiagnostic {
    ResultsDiagnostic {
        code,
        severity,
        field,
        message: Some(code.message().to_owned()),
    }
}

fn error(code: ResultsDiagnosticCode, field: Option<String>) -> ResultsDiagnostic {
    diagnostic(code, Severity::Error, field)
}

fn warning(code: ResultsDiagnosticCode, field: Option<String>) -> ResultsDiagnostic {
    diagnostic(code, Severity::Warning, field)
}

/// The Shape stage, in one walk over the members as written: unknown members dropped with a
/// warning, each schema failure mapped to its code, and a missing member reported after every
/// member its object holds.
#[derive(Default)]
struct Shape {
    diagnostics: Vec<ResultsDiagnostic>,
    failed: bool,
}

/// What a member's value must be.
enum Kind {
    Text { min: usize, max: usize },
    Bool,
}

impl Shape {
    fn fail(&mut self, code: ResultsDiagnosticCode, at: String) {
        self.failed = true;
        self.diagnostics.push(error(code, Some(at)));
    }

    fn unknown(&mut self, at: String) {
        self.diagnostics
            .push(warning(ResultsDiagnosticCode::ResultFieldUnknown, Some(at)));
    }

    /// A string or boolean member, checked and copied.
    fn scalar(&mut self, node: &Node, kind: &Kind, at: String) -> Option<Value> {
        match (node, kind) {
            (Node::String(text), Kind::Text { min, max }) => {
                let length = text.chars().count();
                if length < *min || length > *max {
                    self.fail(ResultsDiagnosticCode::ResultValueLength, at);
                    return None;
                }
                Some(Value::String(text.clone()))
            }
            (Node::Bool(value), Kind::Bool) => Some(Value::Bool(*value)),
            _ => {
                self.fail(ResultsDiagnosticCode::ResultFieldType, at);
                None
            }
        }
    }

    /// An object whose members are all scalars: `fields` names each with its kind, whether it
    /// is required, and its default.
    fn record(
        &mut self,
        node: &Node,
        at: &str,
        fields: &[(&str, Kind, Option<Value>)],
    ) -> Option<Value> {
        let Node::Object(members) = node else {
            self.fail(ResultsDiagnosticCode::ResultFieldType, at.to_owned());
            return None;
        };
        let mut out = serde_json::Map::new();
        for (name, value) in members {
            let pointer = json::child(at, name);
            match fields.iter().find(|(field, _, _)| field == name) {
                Some((_, kind, _)) => {
                    if let Some(value) = self.scalar(value, kind, pointer) {
                        out.insert(name.clone(), value);
                    }
                }
                None => self.unknown(pointer),
            }
        }
        for (name, _, default) in fields {
            if out.contains_key(*name) || members.iter().any(|(member, _)| member == name) {
                continue;
            }
            match default {
                Some(default) => {
                    out.insert((*name).to_owned(), default.clone());
                }
                None => self.fail(
                    ResultsDiagnosticCode::ResultFieldMissing,
                    json::child(at, name),
                ),
            }
        }
        Some(Value::Object(out))
    }

    /// An array of records, bounded in length.
    fn list(
        &mut self,
        node: &Node,
        at: &str,
        max: usize,
        fields: &[(&str, Kind, Option<Value>)],
    ) -> Option<Value> {
        let Node::Array(items) = node else {
            self.fail(ResultsDiagnosticCode::ResultFieldType, at.to_owned());
            return None;
        };
        if items.len() > max {
            self.fail(ResultsDiagnosticCode::ResultItemCount, at.to_owned());
            return None;
        }
        let out: Vec<Value> = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                self.record(item, &json::child(at, &index.to_string()), fields)
            })
            .collect();
        Some(Value::Array(out))
    }

    /// The top-level object under `version`'s schema: a member the version doesn't define is
    /// unknown, so `links` in a version 1 file, and `outputs` in a version 1 or 2 file, are
    /// dropped with a warning. A version 3 file's `outputs` is any JSON value here and null in
    /// the normalized result until the Outputs stage accepts it.
    fn file(&mut self, version: u32, members: &[(String, Node)]) -> Option<Value> {
        let links = version >= LINKS_VERSION;
        let outputs = version >= OUTPUTS_VERSION;
        let mut out = serde_json::Map::new();
        out.insert("overcoil_result".to_owned(), Value::from(version));
        let mut status_seen = false;
        for (name, value) in members {
            let at = json::child("", name);
            let checked = match name.as_str() {
                "overcoil_result" => continue,
                "status" => {
                    status_seen = true;
                    match value {
                        Node::String(text)
                            if ResultStatus::ALL.iter().any(|s| s.as_str() == text) =>
                        {
                            Some(Value::String(text.clone()))
                        }
                        Node::String(_) => {
                            self.fail(ResultsDiagnosticCode::ResultValueNotAllowed, at);
                            None
                        }
                        _ => {
                            self.fail(ResultsDiagnosticCode::ResultFieldType, at);
                            None
                        }
                    }
                }
                "summary" => self.scalar(
                    value,
                    &Kind::Text {
                        min: 0,
                        max: MAX_SUMMARY,
                    },
                    at,
                ),
                "deliverables" => self.list(
                    value,
                    &at,
                    MAX_DELIVERABLES,
                    &[
                        (
                            "path",
                            Kind::Text {
                                min: 1,
                                max: MAX_DELIVERABLE_PATH,
                            },
                            None,
                        ),
                        (
                            "label",
                            Kind::Text {
                                min: 0,
                                max: MAX_LABEL,
                            },
                            Some(Value::String(String::new())),
                        ),
                    ],
                ),
                "checks" => self.list(
                    value,
                    &at,
                    MAX_CHECKS,
                    &[
                        (
                            "name",
                            Kind::Text {
                                min: 1,
                                max: MAX_CHECK_NAME,
                            },
                            None,
                        ),
                        ("ok", Kind::Bool, None),
                        (
                            "evidence",
                            Kind::Text {
                                min: 0,
                                max: MAX_EVIDENCE,
                            },
                            Some(Value::String(String::new())),
                        ),
                    ],
                ),
                "findings" => Some(json::to_value(value)),
                // Null until the Outputs stage accepts them, as inserted below.
                "outputs" if outputs => continue,
                "links" if links => self.list(
                    value,
                    &at,
                    MAX_LINKS,
                    &[
                        (
                            "label",
                            Kind::Text {
                                min: 1,
                                max: MAX_LINK_LABEL,
                            },
                            None,
                        ),
                        (
                            "url",
                            Kind::Text {
                                min: 1,
                                max: MAX_LINK_URL,
                            },
                            None,
                        ),
                    ],
                ),
                _ => {
                    self.unknown(at);
                    continue;
                }
            };
            if let Some(checked) = checked {
                out.insert(name.clone(), checked);
            }
        }
        if !status_seen {
            self.fail(
                ResultsDiagnosticCode::ResultFieldMissing,
                "/status".to_owned(),
            );
        }
        for (name, default) in [
            ("summary", Value::String(String::new())),
            ("deliverables", Value::Array(Vec::new())),
            ("checks", Value::Array(Vec::new())),
            ("findings", Value::Null),
        ] {
            if !members.iter().any(|(member, _)| member == name) {
                out.insert(name.to_owned(), default);
            }
        }
        if links && !members.iter().any(|(member, _)| member == "links") {
            out.insert("links".to_owned(), Value::Array(Vec::new()));
        }
        if outputs {
            out.insert("outputs".to_owned(), Value::Null);
        }
        Some(Value::Object(out))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn findings_are_flagged_unless_null_or_an_empty_container() {
        let with = |findings: Value| ResultFile {
            findings,
            ..serde_json::from_value(json!({"overcoil_result": 1, "status": "complete"})).unwrap()
        };
        for quiet in [json!(null), json!([]), json!({})] {
            assert!(!with(quiet.clone()).flags_findings(), "{quiet}");
        }
        for flagged in [
            json!("x"),
            json!(""),
            json!(0),
            json!(false),
            json!([null]),
            json!({"a": 1}),
        ] {
            assert!(with(flagged.clone()).flags_findings(), "{flagged}");
        }
    }
}
