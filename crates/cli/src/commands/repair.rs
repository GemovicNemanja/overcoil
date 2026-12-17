//! `overcoil repair` and `repair show`: repair packages (`spec/protocol/cli.md`,
//! `spec/results/corrections.md`). A package is evidence an agent reads to propose a fix; it
//! approves nothing, and sharing one with an agent is the person's action in the app.

use std::io;

use serde_json::{Map, Value, json};

use overcoil_protocol::ops::OperationName;

use crate::Streams;
use crate::args::RepairArgs;
use crate::commands::proposals::send;
use crate::commands::run::Context;
use crate::document::Outcome;

/// `repair <run> [--note-file <file>]`, with the note already read.
pub async fn build(
    args: &RepairArgs,
    note: Option<String>,
    request_id: String,
    context: &Context,
) -> Outcome {
    let mut outcome = send(
        "repair",
        OperationName::RepairBuild,
        json!({"run_id": args.run_id, "note": note}),
        request_id,
        context,
    )
    .await;
    outcome.run_id = Some(args.run_id.clone());
    outcome
}

/// `repair show <package>`. Not deduplicated, so it goes through the same call without a
/// request ID.
pub async fn show(repair_package_id: &str, context: &Context) -> Outcome {
    let mut session = match crate::commands::run::session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("repair show", error),
    };
    let mut outcome = Outcome::ok("repair show", Map::new());
    match session
        .connection
        .call(
            OperationName::RepairGet.as_str(),
            match json!({"repair_package_id": repair_package_id}) {
                Value::Object(map) => map,
                _ => Map::new(),
            },
            None,
        )
        .await
    {
        Ok(response) => outcome.body = Ok(response.result.unwrap_or_default()),
        Err(error) => outcome.body = Err(error.into_error()),
    }
    outcome
}

fn text<'a>(value: &'a Map<String, Value>, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("-")
}

/// The package's identity, then the package itself as indented JSON, which escapes every
/// control character a run's output could carry.
fn write_package(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(
        streams.stdout,
        "repair package {}",
        text(result, "repair_package_id")
    )?;
    writeln!(streams.stdout, "run: {}", text(result, "run_id"))?;
    writeln!(streams.stdout, "command: {}", text(result, "command_id"))?;
    writeln!(
        streams.stdout,
        "revision: {}",
        text(result, "full_file_revision")
    )?;
    let package = result.get("package").cloned().unwrap_or(Value::Null);
    let pretty = serde_json::to_string_pretty(&package).map_err(io::Error::other)?;
    writeln!(streams.stdout, "{pretty}")
}

/// A built package, and a reminder of what the person does with it.
pub fn render_build(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    write_package(result, streams)?;
    writeln!(
        streams.stderr,
        "Read it whole before it is shared: redaction is best effort. The person shares it with an agent in the app."
    )
}

/// A package this client may read.
pub fn render_show(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    write_package(result, streams)
}
