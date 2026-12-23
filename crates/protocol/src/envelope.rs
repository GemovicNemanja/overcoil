//! The payload of one frame: `spec/protocol/envelope.schema.json`.
//!
//! Requests are strict, so [`Request`] refuses unknown members. Responses and events are open, so
//! a client ignores members it doesn't know ([`Response`] and [`Event`] keep them out of the type
//! without refusing them).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use overcoil_format::{Severity, string_enum};

use crate::{RequestId, SubscriptionId};

/// One frame's payload, told apart by its `type` member.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Envelope {
    Request(Request),
    Response(Box<Response>),
    Event(Event),
}

impl Envelope {
    /// The `type` member's value.
    pub const fn kind(&self) -> EnvelopeKind {
        match self {
            Self::Request(_) => EnvelopeKind::Request,
            Self::Response(_) => EnvelopeKind::Response,
            Self::Event(_) => EnvelopeKind::Event,
        }
    }
}

string_enum! {
    /// The three envelope kinds.
    pub enum EnvelopeKind {
        Request = "request",
        Response = "response",
        Event = "event",
    }
}

string_enum! {
    /// The `type` member of a request, which is always `request`.
    pub enum RequestTag {
        Request = "request",
    }
}

string_enum! {
    /// The `type` member of a response, which is always `response`.
    pub enum ResponseTag {
        Response = "response",
    }
}

string_enum! {
    /// The `type` member of an event, which is always `event`.
    pub enum EventTag {
        Event = "event",
    }
}

/// A request from a client. Its `params` are the operation's, typed in [`crate::ops`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub protocol: u32,
    #[serde(rename = "type")]
    pub tag: RequestTag,
    pub id: String,
    pub op: String,
    pub params: Map<String, Value>,
    /// Present exactly for the deduplicated operations the envelope schema lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<RequestId>,
}

/// The runtime's answer to one request. `id` is null only when the request couldn't be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub protocol: u32,
    #[serde(rename = "type")]
    pub tag: ResponseTag,
    pub id: Option<String>,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ProtocolError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<RequestId>,
    /// True when the response reports an earlier submission instead of a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deduplicated: Option<bool>,
}

/// An event on a subscription, or a session event when `subscription` is null.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub protocol: u32,
    #[serde(rename = "type")]
    pub tag: EventTag,
    pub subscription: Option<SubscriptionId>,
    pub seq: u64,
    pub event: String,
    pub data: Map<String, Value>,
}

/// The error object. `code` is a name from `spec/protocol/errors.json`, or one of the codes the
/// `policy` and `scheduling` areas own for the approval endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtocolError {
    pub code: String,
    pub message: String,
    /// A JSON Pointer into the request, or null when no single member is at fault.
    pub field: Option<String>,
    pub spans: Vec<Span>,
    pub diagnostics: Vec<Diagnostic>,
    pub retryable: bool,
    pub next_step: Option<NextStep>,
    pub details: Map<String, Value>,
}

/// The usual action after an error. `action` is a name from the registry's `next_step_actions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextStep {
    pub action: String,
    pub text: String,
    /// A suggested CLI command line, or null.
    pub command: Option<String>,
}

/// A position in a source: line and column from 1, byte offset from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Position {
    pub line: u64,
    pub column: u64,
    pub offset: u64,
}

/// A range in a named source; `end` is the position just past the range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub source: String,
    pub start: Position,
    pub end: Position,
}

string_enum! {
    /// A diagnostic's severity: the `format` area's error, warning and note, which the findings
    /// `check` adds use too (`spec/environment/checks.md`). An error makes what it names invalid;
    /// a warning or a note never does, and a note asks for no change.
    pub enum DiagnosticSeverity {
        Error = "error",
        Warning = "warning",
        Note = "note",
    }
}

impl From<Severity> for DiagnosticSeverity {
    fn from(severity: Severity) -> Self {
        match severity {
            Severity::Error => Self::Error,
            Severity::Warning => Self::Warning,
            Severity::Note => Self::Note,
        }
    }
}

/// A command file diagnostic as the protocol carries it, with the `format` area's codes and
/// severities, or a finding `check` adds, and the spans located in a named source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub severity: DiagnosticSeverity,
    pub message: String,
    pub field: Option<String>,
    pub spans: Vec<Span>,
}

string_enum! {
    /// The two output streams a chunk can belong to.
    pub enum Stream {
        Stdout = "stdout",
        Stderr = "stderr",
    }
}

string_enum! {
    /// How a chunk's or a file's bytes are carried in a JSON string.
    pub enum Encoding {
        Utf8 = "utf8",
        Base64 = "base64",
    }
}

/// What redaction writes in place of each covered run of bytes (`spec/protocol/envelopes.md`,
/// output data). A data chunk holding any byte of one has `redacted` set.
pub const REDACTION_MARKER: &str = "[redacted]";

/// A piece of captured output, or a gap where truncation removed bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Chunk {
    #[serde(rename = "data")]
    Data {
        stream: Stream,
        seq: u64,
        /// Every byte of the stream before this chunk, omitted bytes included.
        offset: u64,
        length: u64,
        encoding: Encoding,
        data: String,
        /// True when redaction changed the bytes.
        redacted: bool,
    },
    #[serde(rename = "gap")]
    Gap {
        stream: Stream,
        seq: u64,
        offset: u64,
        length: u64,
    },
}
