//! `overcoil results <run>` (`spec/protocol/cli.md`): one `result.get`, the process outcome the
//! engine observed and the task outcome the routine reported, side by side and never merged.

use std::io;

use serde_json::{Map, Value, json};

use overcoil_protocol::ops::OperationName;

use crate::Streams;
use crate::commands::history::text;
use crate::commands::run::{Context, escape_bytes, json_map, session};
use crate::document::Outcome;

/// `results <run>`: the run's state and ID are the document's, as `run status` gives them.
pub async fn get(run_id: &str, context: &Context) -> Outcome {
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("results", error),
    };
    let mut outcome = Outcome::ok("results", Map::new());
    outcome.run_id = Some(run_id.to_owned());
    match session
        .connection
        .call(
            OperationName::ResultGet.as_str(),
            json_map(json!({"run_id": run_id})),
            None,
        )
        .await
    {
        Ok(response) => {
            let result = response.result.unwrap_or_default();
            outcome.state = result
                .get("state")
                .and_then(Value::as_str)
                .map(str::to_owned);
            outcome.body = Ok(result);
        }
        Err(error) => outcome.body = Err(error.into_error()),
    }
    outcome
}

/// Text the routine wrote, with control characters escaped.
fn routine_text(value: Option<&Value>) -> String {
    escape_bytes(value.and_then(Value::as_str).unwrap_or_default().as_bytes())
}

/// `results` in human mode: the process outcome as the engine observed it, then the task outcome
/// labeled as the routine's own statement, its checks, deliverables and links, then every
/// diagnostic. A link is printed as data, its URL first; nothing opens it.
pub fn render(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(streams.stdout, "run: {}", text(result, "run_id"))?;
    writeln!(streams.stdout, "state: {}", text(result, "state"))?;
    match result.get("process_outcome").and_then(Value::as_object) {
        Some(process) => {
            let ended = match (
                process.get("exit_code").and_then(Value::as_i64),
                process.get("signal").and_then(Value::as_str),
                process.get("spawn_error").and_then(Value::as_str),
            ) {
                (Some(code), _, _) => format!("exit code {code}"),
                (None, Some(signal), _) => format!("signal {signal}"),
                (None, None, Some(error)) => {
                    format!("did not start: {}", escape_bytes(error.as_bytes()))
                }
                (None, None, None) => "no exit observed".to_owned(),
            };
            let duration = process
                .get("duration_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let truncated = ["stdout", "stderr"].iter().any(|stream| {
                process
                    .get(*stream)
                    .and_then(|capture| capture.get("truncated"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            });
            writeln!(
                streams.stdout,
                "process (observed by Overcoil): {ended}, {duration} ms{}",
                if truncated { ", output truncated" } else { "" }
            )?;
        }
        None => writeln!(streams.stdout, "process (observed by Overcoil): none")?,
    }
    match result.get("task_outcome").and_then(Value::as_object) {
        Some(task) => writeln!(
            streams.stdout,
            "task (reported by the routine, not verified): {} (result file {})",
            task.get("status")
                .and_then(Value::as_str)
                .unwrap_or("not reported"),
            text(task, "result_file")
        )?,
        None => writeln!(streams.stdout, "task (reported by the routine): none")?,
    }
    if let Some(reported) = result.get("result").and_then(Value::as_object) {
        let summary = routine_text(reported.get("summary"));
        if !summary.is_empty() {
            writeln!(streams.stdout, "summary (the routine's words): {summary}")?;
        }
        for check in reported
            .get("checks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let ok = check.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let evidence = routine_text(check.get("evidence"));
            writeln!(
                streams.stdout,
                "check (the routine's statement): {} {}{}",
                if ok { "passed" } else { "failed" },
                routine_text(check.get("name")),
                if evidence.is_empty() {
                    String::new()
                } else {
                    format!(": {evidence}")
                }
            )?;
        }
        for deliverable in reported
            .get("deliverables")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let label = routine_text(deliverable.get("label"));
            writeln!(
                streams.stdout,
                "deliverable: {}{}",
                routine_text(deliverable.get("path")),
                if label.is_empty() {
                    String::new()
                } else {
                    format!(" ({label})")
                }
            )?;
        }
        for link in reported
            .get("links")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            writeln!(
                streams.stdout,
                "link (the routine's statement): {} ({})",
                routine_text(link.get("url")),
                routine_text(link.get("label"))
            )?;
        }
    }
    for diagnostic in result
        .get("result_diagnostics")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        writeln!(
            streams.stderr,
            "{} {}{}: {}",
            text(diagnostic, "severity"),
            text(diagnostic, "code"),
            diagnostic
                .get("field")
                .and_then(Value::as_str)
                .map(|field| format!(" at {}", escape_bytes(field.as_bytes())))
                .unwrap_or_default(),
            text(diagnostic, "message")
        )?;
    }
    Ok(())
}
