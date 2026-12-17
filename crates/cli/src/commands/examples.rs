//! `overcoil examples` and `verify`: saved example cases and verification runs
//! (`spec/protocol/cli.md`, `spec/results/examples.md`, `spec/results/verification.md`). A case
//! is written whole from a local directory; a verification's repetitions are real runs through
//! every gate. A passed verification says the recorded cases passed on that version, never that
//! the command is safe or correct.

use std::io;
use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};

use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::OperationName;
use overcoil_runtime::base64;

use crate::args::{ExamplePutArgs, ExampleRemoveArgs, VerifyArgs};
use crate::commands::proposals::send;
use crate::commands::run::{Context, session};
use crate::document::Outcome;
use crate::{Streams, registry};

/// How often a waiting `verify` reads the verification again.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// The files of a case directory, each as the protocol carries it: regular files only, by their
/// path relative to the directory, UTF-8 text as is and any other bytes in base64. A symbolic
/// link is neither followed nor sent.
pub fn read_case_dir(dir: &str) -> Result<Vec<Value>, Box<ProtocolError>> {
    fn walk(base: &Path, at: &Path, out: &mut Vec<(String, Vec<u8>)>) -> io::Result<()> {
        for entry in std::fs::read_dir(at)? {
            let entry = entry?;
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                walk(base, &path, out)?;
            } else if meta.is_file() {
                let relative = path
                    .strip_prefix(base)
                    .map_err(io::Error::other)?
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((relative, std::fs::read(&path)?));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(Path::new(dir), Path::new(dir), &mut files).map_err(|error| {
        registry::error(
            "usage_error",
            format!("--dir couldn't read {dir}: {error}."),
            None,
            json!({"argument": dir}),
        )
    })?;
    files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    Ok(files
        .into_iter()
        .map(|(path, bytes)| match String::from_utf8(bytes) {
            Ok(text) => json!({"path": path, "encoding": "utf8", "content": text}),
            Err(error) => json!({
                "path": path,
                "encoding": "base64",
                "content": base64::encode_standard(error.as_bytes()),
            }),
        })
        .collect())
}

/// One operation that isn't deduplicated, reported as the command's document.
async fn call(command: &str, op: OperationName, params: Value, context: &Context) -> Outcome {
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error(command, error),
    };
    let params = match params {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    match session.connection.call(op.as_str(), params, None).await {
        Ok(response) => Outcome::ok(command, response.result.unwrap_or_default()),
        Err(error) => Outcome::error(command, error.into_error()),
    }
}

/// `examples <command>`.
pub async fn list(command: &str, context: &Context) -> Outcome {
    call(
        "examples",
        OperationName::ExampleList,
        json!({"command": command}),
        context,
    )
    .await
}

/// `examples put <command> <case> --dir <directory> --expect-revision <rev>`, with the files
/// already read.
pub async fn put(
    args: &ExamplePutArgs,
    files: Vec<Value>,
    request_id: String,
    context: &Context,
) -> Outcome {
    send(
        "examples put",
        OperationName::ExamplePut,
        json!({
            "command": args.command,
            "case": args.case,
            "expected_examples_revision": args.expect_revision,
            "files": files,
        }),
        request_id,
        context,
    )
    .await
}

/// `examples remove <command> <case> --expect-revision <rev>`.
pub async fn remove(args: &ExampleRemoveArgs, request_id: String, context: &Context) -> Outcome {
    send(
        "examples remove",
        OperationName::ExampleRemove,
        json!({
            "command": args.command,
            "case": args.case,
            "expected_examples_revision": args.expect_revision,
        }),
        request_id,
        context,
    )
    .await
}

fn state_of(result: &Map<String, Value>) -> Option<String> {
    result
        .get("state")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// `verify <command> [--case <case>]... [--wait]`. Waiting reads `verify.status` until the
/// verification is no longer in progress, and reports that result.
pub async fn verify(args: &VerifyArgs, request_id: String, context: &Context) -> Outcome {
    let mut outcome = send(
        "verify",
        OperationName::VerifyRequest,
        json!({"command": args.command, "cases": args.cases, "expected_revision": null}),
        request_id,
        context,
    )
    .await;
    let Ok(requested) = &outcome.body else {
        return outcome;
    };
    outcome.state = state_of(requested);
    if !args.wait {
        return outcome;
    }
    let Some(verification_id) = requested
        .get("verification_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return outcome;
    };
    loop {
        let status = status(&verification_id, context).await;
        match &status.body {
            Ok(result) if state_of(result).as_deref() == Some("in_progress") => {
                tokio::time::sleep(POLL_INTERVAL).await;
            }
            Ok(result) => {
                outcome.state = state_of(result);
                outcome.body = Ok(result.clone());
                return outcome;
            }
            Err(error) => {
                outcome.body = Err(error.clone());
                return outcome;
            }
        }
    }
}

/// `verify status <verification>`.
pub async fn status(verification_id: &str, context: &Context) -> Outcome {
    let mut outcome = call(
        "verify status",
        OperationName::VerifyStatus,
        json!({"verification_id": verification_id}),
        context,
    )
    .await;
    if let Ok(result) = &outcome.body {
        outcome.state = state_of(result);
    }
    outcome
}

fn text<'a>(value: &'a Map<String, Value>, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("-")
}

/// The cases, then what each executable version's record says.
pub fn render_list(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(
        streams.stdout,
        "examples revision: {}",
        text(result, "examples_revision")
    )?;
    for case in result
        .get("cases")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        writeln!(
            streams.stdout,
            "case {}",
            case.get("name").and_then(Value::as_str).unwrap_or("-")
        )?;
    }
    for line in result
        .get("verification")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        writeln!(
            streams.stdout,
            "{} on executable {} and examples {}",
            text(line, "status"),
            text(line, "executable_digest"),
            text(line, "examples_revision")
        )?;
    }
    Ok(())
}

/// A written or removed case.
pub fn render_write(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(streams.stdout, "case: {}", text(result, "case"))?;
    writeln!(
        streams.stdout,
        "examples revision: {}",
        text(result, "examples_revision")
    )?;
    writeln!(
        streams.stderr,
        "Changing the examples makes earlier verification records historical."
    )
}

/// A verification's state, each case's verdict and each repetition's run.
pub fn render_verification(
    result: &Map<String, Value>,
    streams: &mut Streams<'_>,
) -> io::Result<()> {
    writeln!(
        streams.stdout,
        "verification: {}",
        text(result, "verification_id")
    )?;
    writeln!(streams.stdout, "state: {}", text(result, "state"))?;
    for run in result
        .get("runs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        writeln!(
            streams.stdout,
            "{} #{}: run {} {}",
            text(run, "case"),
            run.get("repetition").and_then(Value::as_u64).unwrap_or(0),
            text(run, "run_id"),
            text(run, "state")
        )?;
    }
    for case in result
        .get("cases")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        let verdict = match case.get("passed") {
            Some(Value::Bool(true)) => "passed",
            Some(Value::Bool(false)) => "failed",
            _ => "not evaluated",
        };
        writeln!(streams.stdout, "case {}: {verdict}", text(case, "case"))?;
    }
    if result.get("state").and_then(Value::as_str) == Some("passed") {
        writeln!(
            streams.stderr,
            "The recorded cases passed on this version; that says nothing about other inputs."
        )?;
    }
    Ok(())
}
