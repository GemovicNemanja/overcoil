//! `overcoil artifacts` and `overcoil state` (`spec/protocol/cli.md`): a page of `artifact.list`
//! or `state.list`, or one artifact's or routine state file's bytes read with `artifact.read` or
//! `state.read` range after range and written to a file the CLI creates, never one that already
//! exists, or to stdout with `--output -`.

use std::fs;
use std::io::{self, Write};

use serde_json::{Map, Value, json};

use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{ArtifactListParams, OperationName, StateListParams};
use overcoil_runtime::base64;

use crate::args::{ArtifactsArgs, StateArgs};
use crate::client;
use crate::commands::history::{call, items, more, page, text};
use crate::commands::run::{Context, escape_bytes, json_map, session};
use crate::document::Outcome;
use crate::{Streams, registry};

/// `artifacts <run> [--limit <n>] [--cursor <c>]`.
pub async fn list(args: &ArtifactsArgs, context: &Context) -> Outcome {
    let params = ArtifactListParams {
        run_id: args.run_id.clone(),
        page: page(args.limit, args.cursor.as_deref()),
    };
    let mut outcome = match client::to_map(&params) {
        Ok(params) => call(context, "artifacts", OperationName::ArtifactList, params).await,
        Err(error) => Outcome::error("artifacts", error.into_error()),
    };
    outcome.run_id = Some(args.run_id.clone());
    outcome
}

/// `state <command> [--limit <n>] [--cursor <c>]`.
pub async fn list_state(args: &StateArgs, context: &Context) -> Outcome {
    let params = StateListParams {
        command: args.command.clone(),
        page: page(args.limit, args.cursor.as_deref()),
    };
    match client::to_map(&params) {
        Ok(params) => call(context, "state", OperationName::StateList, params).await,
        Err(error) => Outcome::error("state", error.into_error()),
    }
}

/// What one ranged read reads: the command it reports as, the read operation, the member naming
/// what holds the file and its value, and the member naming the file.
struct Reading<'a> {
    command: &'static str,
    op: OperationName,
    owner_member: &'static str,
    owner: &'a str,
    file_member: &'static str,
}

fn usage(file: &str, message: String) -> Box<ProtocolError> {
    registry::error("usage_error", message, None, json!({"argument": file}))
}

/// Where the bytes go: a file this command created, or stdout.
pub enum Sink<'a> {
    File { path: String, file: fs::File },
    Stdout(&'a mut dyn Write),
}

impl Sink<'_> {
    /// Creates the file `--output` names, refusing one that already exists; `-` is stdout.
    pub fn open<'a>(
        output: &str,
        stdout: &'a mut dyn Write,
    ) -> Result<Sink<'a>, Box<ProtocolError>> {
        if output == "-" {
            return Ok(Sink::Stdout(stdout));
        }
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output)
        {
            Ok(file) => Ok(Sink::File {
                path: output.to_owned(),
                file,
            }),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(usage(
                output,
                format!("--output {output} already exists; the CLI never overwrites a file."),
            )),
            Err(error) => Err(usage(
                output,
                format!("--output couldn't create {output}: {error}."),
            )),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Sink::File { file, .. } => file.write_all(bytes),
            Sink::Stdout(stdout) => stdout.write_all(bytes),
        }
    }
}

/// `artifacts <run> <name> --output <file>`: every range of the artifact in order, until the
/// runtime says the end is reached. The result is the last `artifact.read` result. A file this
/// command created is removed again when the artifact couldn't be read whole.
pub async fn read(args: &ArtifactsArgs, name: &str, sink: Sink<'_>, context: &Context) -> Outcome {
    let reading = Reading {
        command: "artifacts",
        op: OperationName::ArtifactRead,
        owner_member: "run_id",
        owner: &args.run_id,
        file_member: "name",
    };
    let mut outcome = read_whole(&reading, name, sink, context).await;
    outcome.run_id = Some(args.run_id.clone());
    outcome
}

/// `state <command> <path> --output <file>`: every range of the routine state file in order, as
/// [`read`] reads an artifact.
pub async fn read_state(
    args: &StateArgs,
    path: &str,
    sink: Sink<'_>,
    context: &Context,
) -> Outcome {
    let reading = Reading {
        command: "state",
        op: OperationName::StateRead,
        owner_member: "command",
        owner: &args.command,
        file_member: "path",
    };
    read_whole(&reading, path, sink, context).await
}

async fn read_whole(
    reading: &Reading<'_>,
    name: &str,
    mut sink: Sink<'_>,
    context: &Context,
) -> Outcome {
    let mut outcome = read_into(reading, name, &mut sink, context).await;
    match sink {
        Sink::File { path, file } => {
            let synced = file.sync_all();
            drop(file);
            if let (true, Err(error)) = (outcome.body.is_ok(), synced) {
                outcome.body = Err(usage(
                    &path,
                    format!("--output couldn't write {path}: {error}."),
                ));
            }
            if outcome.body.is_err() {
                let _ = fs::remove_file(&path);
            }
        }
        Sink::Stdout(stdout) => {
            let _ = stdout.flush();
        }
    }
    outcome
}

async fn read_into(
    reading: &Reading<'_>,
    name: &str,
    sink: &mut Sink<'_>,
    context: &Context,
) -> Outcome {
    let command = reading.command;
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error(command, error),
    };
    let mut offset = 0u64;
    loop {
        let params = json_map(json!({
            reading.owner_member: reading.owner,
            reading.file_member: name,
            "offset": offset,
        }));
        let result = match session
            .connection
            .call(reading.op.as_str(), params, None)
            .await
        {
            Ok(response) => response.result.unwrap_or_default(),
            Err(error) => return Outcome::error(command, error.into_error()),
        };
        let data = result.get("data").and_then(Value::as_str);
        let bytes = match result.get("encoding").and_then(Value::as_str) {
            Some("utf8") => data.map(|text| text.as_bytes().to_vec()),
            _ => data.and_then(base64::decode_standard),
        };
        let Some(bytes) = bytes else {
            return Outcome::error(
                command,
                registry::error(
                    "internal_error",
                    format!(
                        "The runtime answered {} with data that isn't text or base64.",
                        reading.op.as_str()
                    ),
                    None,
                    json!({"incident": "artifact_read_data"}),
                ),
            );
        };
        if let Err(error) = sink.write(&bytes) {
            let target = match sink {
                Sink::File { path, .. } => path.clone(),
                Sink::Stdout(_) => "-".to_owned(),
            };
            return Outcome::error(
                command,
                usage(
                    &target,
                    format!("--output couldn't write {target}: {error}."),
                ),
            );
        }
        offset += bytes.len() as u64;
        let eof = result.get("eof").and_then(Value::as_bool).unwrap_or(true);
        // A range that returned nothing ends the read, so a runtime can't keep it looping.
        if eof || bytes.is_empty() {
            return Outcome::ok(command, result);
        }
    }
}

/// `artifacts <run>` in human mode: one line per artifact with its size, type and expiry, or when
/// and why its content was removed; names are escaped.
pub fn render_list(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for item in items(result) {
        let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
        let kept = match item.get("removed_at").and_then(Value::as_str) {
            Some(removed) => format!("removed {removed} ({})", text(item, "removal_reason")),
            None => match item.get("expires_at").and_then(Value::as_str) {
                Some(expires) => format!("kept until {expires}"),
                None => "kept until a person removes it".to_owned(),
            },
        };
        writeln!(
            streams.stdout,
            "{}  {size} bytes  {}  {kept}",
            escape_bytes(text(item, "name").as_bytes()),
            text(item, "media_type"),
        )?;
    }
    more(result, streams)
}

/// `artifacts <run> <name> --output <file>` in human mode: the bytes are already written, so it
/// says on stderr how many, and writes nothing more to stdout.
pub fn render_read(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(
        streams.stderr,
        "{}: {} bytes",
        escape_bytes(text(result, "name").as_bytes()),
        result.get("size").and_then(Value::as_u64).unwrap_or(0)
    )
}

/// `state <command>` in human mode: one line per file with its size, names escaped, then the
/// last measurement on stderr when there is one.
pub fn render_state_list(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for item in items(result) {
        writeln!(
            streams.stdout,
            "{}  {} bytes",
            escape_bytes(text(item, "path").as_bytes()),
            item.get("size").and_then(Value::as_u64).unwrap_or(0),
        )?;
    }
    if let Some(measured) = result.get("routine_state").and_then(Value::as_object) {
        let over = if measured.get("over_limit").and_then(Value::as_bool) == Some(true) {
            ", over the bound"
        } else {
            ""
        };
        writeln!(
            streams.stderr,
            "measured {}: {} files, {} bytes{over}",
            text(measured, "measured_at"),
            measured.get("files").and_then(Value::as_u64).unwrap_or(0),
            measured
                .get("size_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        )?;
    }
    more(result, streams)
}

/// `state <command> <path> --output <file>` in human mode, as [`render_read`].
pub fn render_state_read(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(
        streams.stderr,
        "{}: {} bytes",
        escape_bytes(text(result, "path").as_bytes()),
        result.get("size").and_then(Value::as_u64).unwrap_or(0)
    )
}
