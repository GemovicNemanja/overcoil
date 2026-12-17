//! `overcoil export status` and `export raycast` (`spec/protocol/cli.md`): the Raycast export
//! folder's shims and their states, and making the folder hold the shims of exactly the commands
//! named. An export approves nothing: a shim runs a command through `overcoil run`, which passes
//! every gate. Also `key record`, the Stream Deck plugin's record of a command a key names, which
//! only ever makes the command need approval.

use std::io;

use serde_json::{Map, Value, json};

use overcoil_protocol::ops::OperationName;

use crate::Streams;
use crate::commands::history::{call, items, more, text};
use crate::commands::proposals::send;
use crate::commands::run::Context;
use crate::document::Outcome;

/// `export status`: the first page of `export.status`.
pub async fn status(context: &Context) -> Outcome {
    let params = match json!({"target": "raycast"}) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    call(
        context,
        "export status",
        OperationName::ExportStatus,
        params,
    )
    .await
}

/// `export raycast`: the export folder brought in step with the files' `buttons`.
pub async fn raycast(request_id: String, context: &Context) -> Outcome {
    send(
        "export raycast",
        OperationName::ExportRaycast,
        json!({}),
        request_id,
        context,
    )
    .await
}

/// `key record`: records that a Stream Deck key names the command (`spec/export/stream-deck.md`,
/// key records). The ID is sent as given and never resolved as a reference.
pub async fn key_record(command_id: &str, context: &Context) -> Outcome {
    let mut params = Map::new();
    params.insert(
        "command_id".to_owned(),
        Value::String(command_id.to_owned()),
    );
    call(context, "key record", OperationName::KeyRecord, params).await
}

/// `export status` in human mode: the folder, then one line per shim with its state and path.
pub fn render_status(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(streams.stdout, "folder\t{}", text(result, "folder"))?;
    for item in items(result) {
        writeln!(
            streams.stdout,
            "{}\t{}\t{}",
            text(item, "state"),
            text(item, "path"),
            text(item, "command_id")
        )?;
    }
    more(result, streams)
}

/// `export raycast` in human mode: the folder, then one line per shim with what the export did.
pub fn render_raycast(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(streams.stdout, "folder\t{}", text(result, "folder"))?;
    let listed = |member: &str| {
        result
            .get(member)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    for written in listed("written") {
        let written = written.as_object().cloned().unwrap_or_default();
        writeln!(
            streams.stdout,
            "{}\t{}",
            text(&written, "change"),
            text(&written, "path")
        )?;
    }
    for (member, label) in [("unchanged", "unchanged"), ("removed", "removed")] {
        for file in listed(member) {
            let file = file.as_object().cloned().unwrap_or_default();
            writeln!(streams.stdout, "{label}\t{}", text(&file, "path"))?;
        }
    }
    for conflict in listed("conflicts") {
        let conflict = conflict.as_object().cloned().unwrap_or_default();
        writeln!(
            streams.stdout,
            "left alone ({})\t{}",
            text(&conflict, "reason"),
            text(&conflict, "path")
        )?;
    }
    Ok(())
}
