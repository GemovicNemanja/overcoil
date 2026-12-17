//! `overcoil root list`, `profile list`, `profile show`, `secret list` and `retention show`
//! (`spec/protocol/cli.md`): the human-owned configuration, read so a client can explain state
//! without changing it. Adding a root, editing a profile, setting a secret and reducing retention
//! happen in the app; no command here reads or prints a secret value.

use std::io;

use serde_json::{Map, Value, json};

use overcoil_protocol::ops::OperationName;

use crate::Streams;
use crate::commands::history::{call, items, more, text};
use crate::commands::run::Context;
use crate::document::Outcome;

/// `root list`: the first page of `root.list`.
pub async fn roots(context: &Context) -> Outcome {
    call(context, "root list", OperationName::RootList, Map::new()).await
}

/// `profile list`: the first page of `profile.list`.
pub async fn profiles(context: &Context) -> Outcome {
    call(
        context,
        "profile list",
        OperationName::ProfileList,
        Map::new(),
    )
    .await
}

/// `secret list`: the first page of `secret.list`.
pub async fn secrets(context: &Context) -> Outcome {
    call(
        context,
        "secret list",
        OperationName::SecretList,
        Map::new(),
    )
    .await
}

/// `retention show [--command <command>]`.
pub async fn retention(command: Option<&str>, context: &Context) -> Outcome {
    let mut params = Map::new();
    if let Some(command) = command {
        params.insert("command".to_owned(), Value::from(command));
    }
    call(
        context,
        "retention show",
        OperationName::RetentionShow,
        params,
    )
    .await
}

/// `profile show <name>`.
pub async fn profile(name: &str, context: &Context) -> Outcome {
    let params = match json!({"name": name}) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    call(context, "profile show", OperationName::ProfileShow, params).await
}

/// `root list` in human mode: one line per root with its name, state, whether this client may
/// write proposals in it, and its path.
pub fn render_roots(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for root in items(result) {
        let access = match root.get("writable").and_then(Value::as_bool) {
            Some(true) => "writable",
            _ => "read-only",
        };
        writeln!(
            streams.stdout,
            "{}\t{}\t{access}\t{}",
            text(root, "name"),
            text(root, "state"),
            text(root, "path")
        )?;
    }
    more(result, streams)
}

/// `profile list` in human mode: one line per profile with its name, revision, the preset it
/// came from, how many commands use it, and whether it is stored or a shipped preset no grant has
/// stored yet.
pub fn render_profiles(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for profile in items(result) {
        let stored = match profile.get("stored").and_then(Value::as_bool) {
            Some(false) => "shipped, not stored",
            _ => "stored",
        };
        writeln!(
            streams.stdout,
            "{}\trevision {}\tpreset {}\tused by {}\t{stored}",
            text(profile, "name"),
            number(profile, "revision"),
            text(profile, "preset"),
            number(profile, "used_by")
        )?;
    }
    more(result, streams)
}

/// `secret list` in human mode: one line per slot with its name, when it was created and each
/// command granted it with the variable it fills, or `none`.
pub fn render_secrets(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for slot in items(result) {
        let grants: Vec<String> = slot
            .get("grants")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .map(|grant| format!("{} {}", text(grant, "command_id"), text(grant, "variable")))
            .collect();
        writeln!(
            streams.stdout,
            "{}	created {}	granted to {}",
            text(slot, "slot"),
            text(slot, "created_at"),
            if grants.is_empty() {
                "none".to_owned()
            } else {
                grants.join(", ")
            }
        )?;
    }
    more(result, streams)
}

/// `retention show` in human mode: one line per limit of the global scope, then, when a command
/// was named, one per limit of its own, where `global` says the global value applies.
pub fn render_retention(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    const LIMITS: [&str; 5] = [
        "run_max_age_ms",
        "run_max_count",
        "run_max_output_bytes",
        "artifact_max_age_ms",
        "artifact_budget_bytes",
    ];
    if let Some(global) = result.get("global").and_then(Value::as_object) {
        for limit in LIMITS {
            writeln!(streams.stdout, "global\t{limit}\t{}", number(global, limit))?;
        }
    }
    if let Some(command) = result.get("command").and_then(Value::as_object) {
        let id = text(command, "command_id");
        for limit in &LIMITS[..4] {
            let own = command
                .get(*limit)
                .and_then(Value::as_u64)
                .map_or_else(|| "global".to_owned(), |n| n.to_string());
            writeln!(streams.stdout, "{id}\t{limit}\t{own}")?;
        }
        let only = command.get("metadata_only").and_then(Value::as_bool) == Some(true);
        writeln!(
            streams.stdout,
            "{id}\tmetadata_only\t{}",
            if only { "yes" } else { "no" }
        )?;
    }
    Ok(())
}

/// `profile show` in human mode: the profile's name, revision and origin, the commands that use
/// it, then its content as indented JSON.
pub fn render_profile(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(streams.stdout, "profile: {}", text(result, "name"))?;
    writeln!(streams.stdout, "revision: {}", number(result, "revision"))?;
    if let Some(preset) = result.get("preset").and_then(Value::as_str) {
        writeln!(streams.stdout, "preset: {preset}")?;
    }
    if result.get("stored").and_then(Value::as_bool) == Some(false) {
        writeln!(
            streams.stdout,
            "stored: no; a shipped preset no grant has stored"
        )?;
    }
    let used_by: Vec<&str> = result
        .get("used_by")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if used_by.is_empty() {
        writeln!(streams.stdout, "used by: none")?;
    } else {
        writeln!(streams.stdout, "used by: {}", used_by.join(", "))?;
    }
    if let Some(profile) = result.get("profile") {
        let content = serde_json::to_string_pretty(profile).unwrap_or_default();
        writeln!(streams.stdout, "{content}")?;
    }
    Ok(())
}

fn number(value: &Map<String, Value>, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_u64)
        .map_or_else(|| "-".to_owned(), |n| n.to_string())
}
