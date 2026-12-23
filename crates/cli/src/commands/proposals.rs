//! `overcoil new`, `edit`, `adopt` and `archive`: proposals through managed writes
//! (`spec/protocol/cli.md`).
//! Each reads what it needs locally, sends one deduplicated operation and reports its result.
//! None approves anything: a written file that needs approval waits for the person in the app.

use std::io::{self, Read};

use serde_json::{Map, Value, json};

use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::OperationName;

use crate::args::{AdoptArgs, ArchiveArgs, EditArgs, NewArgs};
use crate::client::{self, ClientError};
use crate::commands::run::Context;
use crate::document::Outcome;
use crate::{Streams, registry};

/// The content a `--file` names, from the file or, with `-`, from stdin. It is sent as text, so
/// it must be UTF-8, as every command file is.
pub fn read_content(source: &str, stdin: &mut dyn Read) -> Result<String, Box<ProtocolError>> {
    read_text("--file", source, stdin)
}

/// The UTF-8 text a file option names, from the file or, with `-`, from stdin. A file that can't
/// be read, or isn't UTF-8, is `usage_error` naming the option.
pub fn read_text(
    option: &str,
    source: &str,
    stdin: &mut dyn Read,
) -> Result<String, Box<ProtocolError>> {
    let usage = |message: String| {
        registry::error("usage_error", message, None, json!({"argument": source}))
    };
    let bytes = if source == "-" {
        let mut bytes = Vec::new();
        stdin
            .read_to_end(&mut bytes)
            .map_err(|error| usage(format!("{option} couldn't read stdin: {error}.")))?;
        bytes
    } else {
        std::fs::read(source)
            .map_err(|error| usage(format!("{option} couldn't read {source}: {error}.")))?
    };
    String::from_utf8(bytes).map_err(|_| usage(format!("{option} {source} isn't UTF-8 text.")))
}

/// Sends one deduplicated operation and reports its answer as the command's document.
pub(crate) async fn send(
    command: &str,
    op: OperationName,
    params: Value,
    request_id: String,
    context: &Context,
) -> Outcome {
    send_as(command, op, |_| params, request_id, context).await
}

/// [`send`], with the parameters made from the principal the session authenticated as.
pub(crate) async fn send_as(
    command: &str,
    op: OperationName,
    params: impl FnOnce(&overcoil_protocol::ops::Principal) -> Value,
    request_id: String,
    context: &Context,
) -> Outcome {
    let support = match context.support.as_ref() {
        Ok(support) => support,
        Err(reason) => {
            return Outcome::error(command, ClientError::Support(reason.clone()).into_error());
        }
    };
    let mut session = match client::open_session(support, &context.identity).await {
        Ok(session) => session,
        Err(error) => return Outcome::error(command, error.into_error()),
    };
    let params = match params(&session.principal) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    let response = match session
        .connection
        .call_raw(op.as_str(), params, Some(&request_id))
        .await
    {
        Ok(response) => response,
        Err(error) => return Outcome::error(command, error.into_error()),
    };
    let mut outcome = Outcome::ok(command, Map::new());
    outcome.request_id = response.request_id.clone();
    outcome.deduplicated = response.deduplicated;
    outcome.body = match (response.ok, response.result, response.error) {
        (true, Some(result), _) => Ok(result),
        (_, _, Some(error)) => Err(Box::new(error)),
        _ => Err(registry::simple(
            "internal_error",
            format!(
                "The runtime answered {} without a result or an error.",
                op.as_str()
            ),
        )),
    };
    outcome
}

/// `new --root <name> --path <path> --file <file>`.
pub async fn new(
    args: &NewArgs,
    content: String,
    request_id: String,
    context: &Context,
) -> Outcome {
    send(
        "new",
        OperationName::ProposalCreate,
        json!({"root": args.root, "path": args.path, "content": content}),
        request_id,
        context,
    )
    .await
}

/// `edit <command> (--file <file> | --edits <file>) --expect-revision <rev>`. `text` is what
/// the option named: the whole content, or the edits as a JSON array, which the runtime checks.
pub async fn edit(args: &EditArgs, text: String, request_id: String, context: &Context) -> Outcome {
    let mut params = json!({
        "command": args.command,
        "expected_revision": args.expect_revision,
    });
    if let Some(source) = &args.edits {
        match serde_json::from_str::<Value>(&text) {
            Ok(edits) => params["edits"] = edits,
            Err(error) => {
                return Outcome::error(
                    "edit",
                    registry::error(
                        "usage_error",
                        format!("--edits {source} isn't JSON: {error}."),
                        None,
                        json!({"argument": source}),
                    ),
                );
            }
        }
    } else {
        params["content"] = Value::String(text);
    }
    send(
        "edit",
        OperationName::ProposalUpdate,
        params,
        request_id,
        context,
    )
    .await
}

/// `adopt <root>/<path> --expect-revision <rev>`.
pub async fn adopt(args: &AdoptArgs, request_id: String, context: &Context) -> Outcome {
    send(
        "adopt",
        OperationName::ProposalAdopt,
        json!({
            "root": args.root,
            "path": args.path,
            "expected_revision": args.expect_revision,
        }),
        request_id,
        context,
    )
    .await
}

/// `archive <command> --expect-revision <rev>`.
pub async fn archive(args: &ArchiveArgs, request_id: String, context: &Context) -> Outcome {
    send(
        "archive",
        OperationName::ProposalArchive,
        json!({
            "command": args.command,
            "expected_revision": args.expect_revision,
        }),
        request_id,
        context,
    )
    .await
}

fn text<'a>(value: &'a Map<String, Value>, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("-")
}

/// The written command in human mode, its warnings on stderr, and, when it needs approval, a
/// reminder that it waits for review; for an archive, the command and the revision its tombstone keeps.
pub fn render(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let Some(command) = result.get("command").and_then(Value::as_object) else {
        if result.contains_key("tombstone_revision") {
            writeln!(streams.stdout, "archived {}", text(result, "command_id"))?;
            writeln!(
                streams.stdout,
                "revision: {}",
                text(result, "tombstone_revision")
            )?;
            writeln!(streams.stderr, "The person can restore it in the app.")?;
        }
        return Ok(());
    };
    writeln!(
        streams.stdout,
        "{}/{} ({})",
        text(command, "root"),
        text(command, "name"),
        text(command, "id")
    )?;
    writeln!(
        streams.stdout,
        "revision: {}",
        text(command, "full_file_revision")
    )?;
    if let Some(previous) = result.get("previous_revision").and_then(Value::as_str) {
        writeln!(streams.stdout, "previous revision: {previous}")?;
    }
    writeln!(
        streams.stdout,
        "review state: {}",
        text(command, "review_state")
    )?;
    for diagnostic in result
        .get("diagnostics")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        writeln!(
            streams.stderr,
            "{}: {}: {}",
            text(diagnostic, "severity"),
            text(diagnostic, "code"),
            text(diagnostic, "message")
        )?;
    }
    if text(command, "review_state") != "approved"
        && command.get("needs_approval").and_then(Value::as_bool) != Some(false)
    {
        writeln!(
            streams.stderr,
            "Nothing runs until the person reviews and approves it in the app."
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reminder that a written command waits is for one that needs approval, or one whose need
    /// the runtime couldn't tell; a low-risk command it says needs none runs as it is.
    #[test]
    fn only_a_command_that_needs_approval_is_said_to_wait() {
        for (needs, waits) in [
            (Value::Bool(true), true),
            (Value::Null, true),
            (Value::Bool(false), false),
        ] {
            let result = serde_json::json!({"command": {
                "id": "a", "root": "r", "name": "n", "full_file_revision": "f",
                "review_state": "proposed", "needs_approval": needs,
            }});
            let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
            let mut streams = Streams {
                stdin: &mut std::io::empty(),
                stdout: &mut stdout,
                stderr: &mut stderr,
            };
            render(result.as_object().unwrap(), &mut streams).unwrap();
            let said = String::from_utf8(stderr).unwrap();
            assert_eq!(said.contains("approves it in the app"), waits, "{needs}");
        }
    }

    #[test]
    fn content_comes_from_stdin_or_a_file_and_must_be_utf8() {
        let mut stdin: &[u8] = b"---\novercoil: 1\n";
        assert_eq!(read_content("-", &mut stdin).unwrap(), "---\novercoil: 1\n");
        let mut stdin: &[u8] = b"\xff";
        assert_eq!(
            read_content("-", &mut stdin).unwrap_err().code,
            "usage_error"
        );
        let mut empty: &[u8] = b"";
        let missing = read_content("/nonexistent/overcoil-proposal.md", &mut empty).unwrap_err();
        assert_eq!(missing.code, "usage_error");
        assert_eq!(
            missing.details["argument"],
            "/nonexistent/overcoil-proposal.md"
        );
    }
}
