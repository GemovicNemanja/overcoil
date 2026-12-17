//! The CLI's JSON output: `spec/protocol/cli-output.schema.json`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use overcoil_format::string_enum;

use crate::envelope::{Diagnostic, NextStep, ProtocolError};
use crate::{RequestId, RunId};

/// The one CLI JSON output version this crate writes, carried in `overcoil_cli`.
pub const CLI_OUTPUT_VERSION: u32 = 1;

/// A document the CLI writes to stdout in JSON mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CliDocument {
    Result(Box<ResultDocument>),
    Event(EventDocument),
}

string_enum! {
    /// The `type` member of a result document.
    pub enum ResultTag {
        Result = "result",
    }
}

string_enum! {
    /// The `type` member of an event document.
    pub enum EventDocumentTag {
        Event = "event",
    }
}

string_enum! {
    /// The events a `--follow` stream carries as documents.
    pub enum CliEvent {
        RunState = "run.state",
        RunOutput = "run.output",
        RunStep = "run.step",
    }
}

/// The one document every command writes, or the last line of a `--follow` stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultDocument {
    pub overcoil_cli: u32,
    #[serde(rename = "type")]
    pub tag: ResultTag,
    pub command: String,
    pub ok: bool,
    /// Always equal to the process's exit code.
    pub exit_code: i32,
    pub state: Option<String>,
    pub request_id: Option<RequestId>,
    pub deduplicated: Option<bool>,
    pub run_id: Option<RunId>,
    /// The last operation's result, or one of the CLI-local results below.
    pub result: Option<Map<String, Value>>,
    pub error: Option<ProtocolError>,
    pub next_step: Option<NextStep>,
}

/// One line of a `--follow` stream before the result document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventDocument {
    pub overcoil_cli: u32,
    #[serde(rename = "type")]
    pub tag: EventDocumentTag,
    pub event: CliEvent,
    pub data: Map<String, Value>,
}

/// The result of `overcoil check`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckResult {
    pub files: Vec<CheckedFile>,
}

/// One file `overcoil check` reported on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedFile {
    pub source: String,
    pub valid: bool,
    pub diagnostics: Vec<Diagnostic>,
}

/// The result of `overcoil format`, and of the MCP adapter's `command.validate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormatResult {
    pub source: String,
    pub valid: bool,
    pub diagnostics: Vec<Diagnostic>,
    /// The canonical text, or null when the file has an error.
    pub content: Option<String>,
}

/// The result of `overcoil --version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionResult {
    pub cli_version: String,
    pub protocol_versions: Vec<u32>,
    pub output_versions: Vec<u32>,
}

/// The result of `overcoil doctor`: the `doctor.report` result with the client's own findings
/// first and the probes' findings after the report's, and the probes `--probe` named.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorResult {
    pub generated_at: crate::Time,
    pub findings: Vec<crate::ops::Finding>,
    pub probes_available: Vec<String>,
    /// What each probe ran; absent when no probe was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probes: Option<Vec<crate::ops::Probe>>,
}

/// The result of `overcoil show`: `command.show`'s result, with `command.source`'s,
/// `command.revisions`', `command.graph`'s and `command.dependents`' when `--source`,
/// `--revisions`, `--graph` and `--used-by` asked for them, and null otherwise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowResult {
    pub command: crate::ops::CommandShowResult,
    pub source: Option<crate::ops::CommandSourceResult>,
    pub revisions: Option<crate::ops::CommandRevisionsResult>,
    pub graph: Option<crate::ops::CommandGraphResult>,
    pub dependents: Option<crate::ops::CommandDependentsResult>,
}
