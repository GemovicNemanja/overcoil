//! `overcoil profile save`, `profile delete`, `request create`, `request status` and
//! `secret import` (`spec/protocol/cli.md`): an agent's own change to a profile no approved
//! command uses, and a request for a decision only the person makes, which decides nothing until
//! they answer it in the app. Nothing here approves, grants or answers anything, and `secret
//! import` reads no file: the runtime reads it once the person approves.

use std::io;

use serde_json::{Map, Value, json};

use overcoil_protocol::decisions::SecretImportDecision;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::OperationName;

use crate::args::{ProfileSaveArgs, RequestCreateArgs};
use crate::commands::history::{call, text};
use crate::commands::proposals::{send, send_as};
use crate::commands::run::Context;
use crate::document::Outcome;
use crate::{Streams, registry};

/// A JSON object read from the file an option names.
fn object(
    option: &str,
    source: &str,
    written: &str,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let usage = |message: String| {
        registry::error("usage_error", message, None, json!({"argument": source}))
    };
    match serde_json::from_str::<Value>(written) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(usage(format!(
            "{option} {source} holds JSON that isn't an object."
        ))),
        Err(error) => Err(usage(format!("{option} {source} isn't JSON: {error}."))),
    }
}

/// `profile save <name> --file <file> --expect-revision <rev>`.
pub async fn profile_save(
    args: &ProfileSaveArgs,
    written: &str,
    request_id: String,
    context: &Context,
) -> Outcome {
    let profile = match object("--file", &args.file, written) {
        Ok(profile) => profile,
        Err(error) => return Outcome::error("profile save", error),
    };
    send(
        "profile save",
        OperationName::ProfileSave,
        json!({"name": args.name, "base_revision": args.expect_revision, "profile": profile}),
        request_id,
        context,
    )
    .await
}

/// `profile delete <name> --expect-revision <rev>`.
pub async fn profile_delete(
    name: &str,
    revision: u64,
    request_id: String,
    context: &Context,
) -> Outcome {
    send(
        "profile delete",
        OperationName::ProfileDelete,
        json!({"name": name, "revision": revision}),
        request_id,
        context,
    )
    .await
}

fn with_state(mut outcome: Outcome) -> Outcome {
    outcome.state = outcome
        .body
        .as_ref()
        .ok()
        .and_then(|result| result.get("state"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    outcome
}

/// `request create <kind> --decision-json <file>`.
pub async fn request_create(
    args: &RequestCreateArgs,
    written: &str,
    request_id: String,
    context: &Context,
) -> Outcome {
    let decision = match object("--decision-json", &args.decision_json, written) {
        Ok(decision) => decision,
        Err(error) => return Outcome::error("request create", error),
    };
    with_state(
        send(
            "request create",
            OperationName::RequestCreate,
            json!({"kind": args.kind.as_str(), "decision": decision}),
            request_id,
            context,
        )
        .await,
    )
}

/// `client request-access`: asks the person to let this client read every run, its output and
/// files and every repair package, the capability `runs.observe_all` granted apart to a
/// command-line client (`spec/protocol/principals.md`, reading what a client didn't start). It
/// is a request of kind `grant_capability` for the principal the session authenticates as, which
/// decides nothing until the person allows it in the app with Touch ID.
pub async fn request_access(request_id: String, context: &Context) -> Outcome {
    with_state(
        send_as(
            "client request-access",
            OperationName::RequestCreate,
            |principal| {
                json!({"kind": "grant_capability",
                       "decision": {"principal_id": principal.principal_id,
                                    "capability": "runs.observe_all"}})
            },
            request_id,
            context,
        )
        .await,
    )
}

/// `secret import --from <file> (--key <key> | --whole-file) --slot <slot>...`: the request
/// `secret.import` makes.
pub async fn secret_import(
    decision: &SecretImportDecision,
    request_id: String,
    context: &Context,
) -> Outcome {
    let params = match serde_json::to_value(decision) {
        Ok(params) => params,
        Err(error) => {
            return Outcome::error(
                "secret import",
                registry::error(
                    "internal_error",
                    format!("The request could not be written: {error}."),
                    None,
                    json!({}),
                ),
            );
        }
    };
    with_state(
        send(
            "secret import",
            OperationName::SecretImport,
            params,
            request_id,
            context,
        )
        .await,
    )
}

/// The value `secret add` reads from standard input, with one trailing line ending removed. A
/// terminal is refused, since what is typed there is echoed, and so is input that isn't UTF-8;
/// neither refusal quotes what was read.
pub fn typed_value(terminal: bool, stdin: &mut dyn io::Read) -> Result<String, Box<ProtocolError>> {
    let usage =
        |message: &str| registry::error("usage_error", message, None, json!({"argument": null}));
    if terminal {
        return Err(usage(
            "secret add reads the value from standard input, never from a terminal, which would show it: pipe it in.",
        ));
    }
    let mut bytes = Vec::new();
    stdin
        .read_to_end(&mut bytes)
        .map_err(|_| usage("secret add could not read standard input."))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| usage("The value on standard input isn\u{2019}t UTF-8 text."))?;
    let trimmed = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text);
    Ok(trimmed.to_owned())
}

/// `secret add <slot>`: the request `secret.add` makes, with the value, which the runtime holds
/// in memory until the person decides. It carries no `request_id`, so no deduplication record
/// derives anything from the value.
pub async fn secret_add(slot: &str, value: String, context: &Context) -> Outcome {
    let mut params = Map::new();
    params.insert("slot".to_owned(), Value::from(slot));
    params.insert("value".to_owned(), Value::from(value));
    with_state(call(context, "secret add", OperationName::SecretAdd, params).await)
}

/// `request status <request>`.
pub async fn request_status(request_id: &str, context: &Context) -> Outcome {
    let params = match json!({"request_id": request_id}) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    with_state(
        call(
            context,
            "request status",
            OperationName::RequestStatus,
            params,
        )
        .await,
    )
}

/// `profile save` and `profile delete` in human mode: the profile and the revision written.
pub fn render_profile(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(
        streams.stdout,
        "{}\trevision {}",
        text(result, "name"),
        result.get("revision").and_then(Value::as_u64).unwrap_or(0)
    )
}

/// `request create`, `request status` and `secret import` in human mode: the request and where
/// it stands, with the person's note when they declined it and each entry an import didn't save.
pub fn render_request(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(
        streams.stdout,
        "{}\t{}",
        text(result, "request_id"),
        text(result, "state")
    )?;
    if text(result, "state") == "pending" {
        writeln!(
            streams.stderr,
            "The request waits for the person to answer it in Overcoil."
        )?;
    }
    if let Some(note) = result.get("note").and_then(Value::as_str) {
        writeln!(streams.stdout, "note: {note}")?;
    }
    for failure in result
        .get("failures")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        writeln!(
            streams.stdout,
            "not saved: {}\t{}",
            text(failure.as_object().unwrap_or(&Map::new()), "slot"),
            text(failure.as_object().unwrap_or(&Map::new()), "reason")
        )?;
    }
    Ok(())
}
