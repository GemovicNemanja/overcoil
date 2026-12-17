//! The result document every command writes in JSON mode, and the exit code table of
//! `spec/protocol/cli.md`.

use std::io::{self, Write};

use serde_json::{Map, Value};

use overcoil_protocol::cli_output::{
    CLI_OUTPUT_VERSION, CliEvent, EventDocument, EventDocumentTag, ResultDocument, ResultTag,
};
use overcoil_protocol::envelope::{NextStep, ProtocolError};

use crate::Streams;
use crate::registry;

/// What a command produced, before it becomes a document: the last operation's result, or the
/// error that stopped it, with the identifiers the document reports.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub command: String,
    pub state: Option<String>,
    pub request_id: Option<String>,
    pub deduplicated: Option<bool>,
    pub run_id: Option<String>,
    pub body: Result<Map<String, Value>, Box<ProtocolError>>,
}

impl Outcome {
    pub fn ok(command: &str, result: Map<String, Value>) -> Self {
        Self {
            command: command.to_owned(),
            state: None,
            request_id: None,
            deduplicated: None,
            run_id: None,
            body: Ok(result),
        }
    }

    pub fn error(command: &str, error: Box<ProtocolError>) -> Self {
        Self {
            command: command.to_owned(),
            state: None,
            request_id: None,
            deduplicated: None,
            run_id: None,
            body: Err(error),
        }
    }

    /// The document, with `exit_code` from the table and `next_step` from the error or the
    /// outcome that waits for the person.
    pub fn document(&self) -> ResultDocument {
        let (ok, result, error) = match &self.body {
            Ok(result) => (true, Some(result.clone()), None),
            Err(error) => (false, None, Some((**error).clone())),
        };
        let exit_code = exit_code(
            &self.command,
            ok,
            self.state.as_deref(),
            result.as_ref(),
            error.as_ref(),
        )
        .unwrap_or_else(|| registry::exit_named("internal_error").unwrap_or(1));
        let next_step = match &error {
            Some(error) => error.next_step.clone(),
            None if matches!(
                self.state.as_deref(),
                Some("awaiting_confirmation" | "awaiting_person")
            ) || waits_as_request(&self.command, self.state.as_deref()) =>
            {
                registry::next_step("wait_for_person")
            }
            None => None,
        };
        ResultDocument {
            overcoil_cli: CLI_OUTPUT_VERSION,
            tag: ResultTag::Result,
            command: self.command.clone(),
            ok,
            exit_code,
            state: self.state.clone(),
            request_id: self.request_id.clone(),
            deduplicated: if self.request_id.is_some() {
                Some(self.deduplicated.unwrap_or(false))
            } else {
                None
            },
            run_id: self.run_id.clone(),
            result,
            error,
            next_step,
        }
    }
}

/// Whether the document is a client's request still waiting for the person.
fn waits_as_request(command: &str, state: Option<&str>) -> bool {
    matches!(
        command,
        "request create"
            | "request status"
            | "secret import"
            | "secret add"
            | "client request-access"
    ) && state == Some("pending")
}

/// The states a run can't leave.
pub const TERMINAL_STATES: &[&str] = &[
    "succeeded",
    "failed",
    "cancelled",
    "timed_out",
    "interrupted_unknown",
    "rejected",
];

/// The exit code for a document, from the table in `cli.md`. An error exits with its code's
/// registry exit. `None` means the command has rules of its own that this CLI doesn't produce
/// documents for.
pub fn exit_code(
    command: &str,
    ok: bool,
    state: Option<&str>,
    result: Option<&Map<String, Value>>,
    error: Option<&ProtocolError>,
) -> Option<i32> {
    if !ok {
        return registry::exit_code(&error?.code);
    }
    match command {
        "check" => {
            let invalid = result?
                .get("files")?
                .as_array()?
                .iter()
                .any(|file| file.get("valid") == Some(&Value::Bool(false)));
            registry::exit_named(if invalid { "invalid_definition" } else { "ok" })
        }
        "format" => {
            let invalid = result?.get("valid") == Some(&Value::Bool(false));
            registry::exit_named(if invalid { "invalid_definition" } else { "ok" })
        }
        "run" => match result?.get("run") {
            // A waited run: the result is its final `run.status`.
            Some(run) => {
                let task = run.get("task_outcome").and_then(Value::as_object);
                let status = task.and_then(|t| t.get("status")).and_then(Value::as_str);
                let result_file = task
                    .and_then(|t| t.get("result_file"))
                    .and_then(Value::as_str);
                // A flow's run that went on past a failed step finished with a failed step.
                let continued = run
                    .get("flow")
                    .and_then(|flow| flow.get("continued_past_failure"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let name = match state? {
                    "succeeded" => match (status, result_file) {
                        (Some("incomplete" | "failed"), _) | (_, Some("invalid")) => {
                            "outcome_not_complete"
                        }
                        _ if continued => "outcome_not_complete",
                        _ => "ok",
                    },
                    "failed" | "timed_out" | "cancelled" | "interrupted_unknown" => "run_failed",
                    _ => return None,
                };
                registry::exit_named(name)
            }
            None => registry::exit_named(if state == Some("awaiting_confirmation") {
                "needs_person"
            } else {
                "ok"
            }),
        },
        "request create"
        | "request status"
        | "secret import"
        | "secret add"
        | "client request-access" => registry::exit_named(if waits_as_request(command, state) {
            "needs_person"
        } else {
            "ok"
        }),
        "client enroll" => registry::exit_named(match state? {
            "awaiting_person" => "needs_person",
            "approved" => "ok",
            _ => return None,
        }),
        "doctor" => {
            let error_found = result?
                .get("findings")?
                .as_array()?
                .iter()
                .any(|finding| finding.get("severity") == Some(&Value::from("error")));
            registry::exit_named(if error_found { "blocked" } else { "ok" })
        }
        // Waited, the result is the final `verify.status`: every repetition passed, or not. Not
        // waited, it is the request's, and a run waiting for the person says so.
        "verify" => registry::exit_named(match state? {
            "passed" => "ok",
            "failed" | "incomplete" => "outcome_not_complete",
            "in_progress" => {
                let waiting = result?
                    .get("runs")
                    .and_then(Value::as_array)
                    .is_some_and(|runs| {
                        runs.iter().any(|run| {
                            run.get("state") == Some(&Value::from("awaiting_confirmation"))
                        })
                    });
                if waiting { "needs_person" } else { "ok" }
            }
            _ => return None,
        }),
        _ => registry::exit_named("ok"),
    }
}

/// Writes the outcome as the command line asked: one JSON document on stdout, or the human form
/// with `render` for a result and the error on stderr. Returns the exit code.
pub fn write(
    outcome: &Outcome,
    json: bool,
    streams: &mut Streams<'_>,
    render: impl FnOnce(&Map<String, Value>, &mut Streams<'_>) -> io::Result<()>,
) -> i32 {
    let document = outcome.document();
    if json {
        let mut text = serde_json::to_string(&document).unwrap_or_default();
        text.push('\n');
        let _ = streams.stdout.write_all(text.as_bytes());
        let _ = streams.stdout.flush();
        return document.exit_code;
    }
    match &outcome.body {
        Ok(result) => {
            let _ = render(result, streams);
            let _ = streams.stdout.flush();
        }
        Err(error) => {
            let _ = write_error(streams.stderr, error);
        }
    }
    if let Some(next_step) = document.next_step.filter(|_| outcome.body.is_ok()) {
        let _ = writeln!(streams.stderr, "next step: {}", next_step.text);
    }
    document.exit_code
}

/// One line of a `--follow` stream before its result document: an event document carrying the
/// event's data unchanged.
pub fn write_event(
    stdout: &mut dyn Write,
    event: CliEvent,
    data: &Map<String, Value>,
) -> io::Result<()> {
    let document = EventDocument {
        overcoil_cli: CLI_OUTPUT_VERSION,
        tag: EventDocumentTag::Event,
        event,
        data: data.clone(),
    };
    let mut text = serde_json::to_string(&document).map_err(io::Error::other)?;
    text.push('\n');
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

/// The human form of an error: the message, each diagnostic at its first span, then the next
/// step.
pub fn write_error(stderr: &mut dyn Write, error: &ProtocolError) -> io::Result<()> {
    writeln!(stderr, "overcoil: {} ({})", error.message, error.code)?;
    for diagnostic in &error.diagnostics {
        match diagnostic.spans.first() {
            Some(span) => writeln!(
                stderr,
                "{}:{}:{}: {} {}: {}",
                span.source,
                span.start.line,
                span.start.column,
                diagnostic.severity.as_str(),
                diagnostic.code,
                diagnostic.message
            )?,
            None => writeln!(
                stderr,
                "{} {}: {}",
                diagnostic.severity.as_str(),
                diagnostic.code,
                diagnostic.message
            )?,
        }
    }
    if let Some(NextStep { text, command, .. }) = &error.next_step {
        match command {
            Some(command) => writeln!(stderr, "next step: {text} ({command})")?,
            None => writeln!(stderr, "next step: {text}")?,
        }
    }
    Ok(())
}
