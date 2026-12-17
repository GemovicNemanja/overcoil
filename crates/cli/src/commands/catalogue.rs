//! `overcoil list` and `overcoil show` (`spec/protocol/cli.md`): the catalogue as the principal
//! may read it, invalid and unavailable entries included.

use std::io;

use serde_json::{Map, Value, json};

use overcoil_protocol::ops::{CommandListParams, OperationName};

use crate::Streams;
use crate::args::{ListArgs, ShowArgs};
use crate::client;
use crate::commands::history::{call, items, more, page, text};
use crate::commands::run::{Context, escape_bytes, session};
use crate::document::Outcome;

/// `list`: one `command.list` page. Options not given are left out, so the runtime's defaults
/// apply.
pub async fn list(args: &ListArgs, context: &Context) -> Outcome {
    let params = CommandListParams {
        root: args.root.clone().map(Some),
        catalogue_states: (!args.catalogue_states.is_empty())
            .then(|| args.catalogue_states.clone()),
        review_states: (!args.review_states.is_empty()).then(|| args.review_states.clone()),
        tags: (!args.tags.is_empty()).then(|| args.tags.clone()),
        query: args.query.clone().map(Some),
        archived: args.archived.then_some(true),
        page: page(args.limit, args.cursor.as_deref()),
    };
    match client::to_map(&params) {
        Ok(params) => call(context, "list", OperationName::CommandList, params).await,
        Err(error) => Outcome::error("list", error.into_error()),
    }
}

/// `show`: `command.show`, then `command.source` with `--source`, the first page of
/// `command.revisions` with `--revisions`, a flow's `command.graph` with `--graph` and the first
/// page of `command.dependents` with `--used-by`, over one session, as one `show_result`. The
/// later operations name the command by the ID `command.show` resolved, when it has one, so all
/// of them describe the same command. The first refusal ends the command with its error.
pub async fn show(args: &ShowArgs, context: &Context) -> Outcome {
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("show", error),
    };
    let mut ask = async |op: OperationName, command: &str| {
        session
            .connection
            .call(op.as_str(), object(json!({"command": command})), None)
            .await
            .map(|response| Value::Object(response.result.unwrap_or_default()))
            .map_err(|error| error.into_error())
    };
    let shown = match ask(OperationName::CommandShow, &args.command).await {
        Ok(shown) => shown,
        Err(error) => return Outcome::error("show", error),
    };
    let reference = shown
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or(&args.command)
        .to_owned();
    let mut result = Map::new();
    result.insert("command".to_owned(), shown);
    for (asked, member, op) in [
        (args.source, "source", OperationName::CommandSource),
        (args.revisions, "revisions", OperationName::CommandRevisions),
        (args.graph, "graph", OperationName::CommandGraph),
        (args.used_by, "dependents", OperationName::CommandDependents),
    ] {
        let value = if asked {
            match ask(op, &reference).await {
                Ok(value) => value,
                Err(error) => return Outcome::error("show", error),
            }
        } else {
            Value::Null
        };
        result.insert(member.to_owned(), value);
    }
    Outcome::ok("show", result)
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// The entry's `root/name`, or its source path when the file declares no name.
fn label(entry: &Map<String, Value>) -> String {
    match entry.get("name").and_then(Value::as_str) {
        Some(name) => format!("{}/{name}", text(entry, "root")),
        None => {
            let source = entry.get("source").and_then(Value::as_object);
            format!(
                "{}/{}",
                source.map_or("-", |s| text(s, "root")),
                source.map_or("-", |s| text(s, "path"))
            )
        }
    }
}

fn title(entry: &Map<String, Value>) -> String {
    entry
        .get("authored")
        .and_then(Value::as_object)
        .map_or_else(
            || "-".to_owned(),
            |a| escape_bytes(text(a, "title").as_bytes()),
        )
}

/// `list` in human mode: one line per entry with its `root/name`, catalogue state, review state
/// and title, then the next cursor on stderr when there is one.
pub fn render_list(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for entry in items(result) {
        let disabled = if entry.get("disabled").and_then(Value::as_bool) == Some(true) {
            "\tdisabled"
        } else {
            ""
        };
        writeln!(
            streams.stdout,
            "{}\t{}\t{}\t{}{disabled}",
            label(entry),
            text(entry, "catalogue_state"),
            text(entry, "review_state"),
            title(entry)
        )?;
    }
    more(result, streams)
}

/// `show` in human mode: the command's main members one per line, its diagnostics, its static
/// notes, then the file's bytes with control characters escaped, then one line per revision.
pub fn render_show(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    if let Some(command) = result.get("command").and_then(Value::as_object) {
        writeln!(streams.stdout, "command: {}", label(command))?;
        writeln!(streams.stdout, "id: {}", text(command, "id"))?;
        writeln!(streams.stdout, "title: {}", title(command))?;
        for key in [
            "catalogue_state",
            "review_state",
            "effective_policy",
            "full_file_revision",
        ] {
            writeln!(
                streams.stdout,
                "{}: {}",
                key.replace('_', " "),
                text(command, key)
            )?;
        }
        if command.get("disabled").and_then(Value::as_bool) == Some(true) {
            writeln!(streams.stdout, "disabled: yes")?;
        }
        let declared = command
            .get("authored")
            .and_then(|a| a.get("params"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .map(|p| format!("{} ({})", text(p, "name"), text(p, "type")))
            .collect::<Vec<_>>();
        if !declared.is_empty() {
            writeln!(streams.stdout, "inputs: {}", declared.join(", "))?;
        }
        for diagnostic in command
            .get("diagnostics")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
        {
            writeln!(
                streams.stdout,
                "{} {}: {}",
                text(diagnostic, "severity"),
                text(diagnostic, "code"),
                escape_bytes(text(diagnostic, "message").as_bytes())
            )?;
        }
        for advisory in command
            .get("advisories")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
        {
            let line = advisory
                .get("span")
                .and_then(|span| span.get("start"))
                .and_then(|start| start.get("line"))
                .and_then(Value::as_u64)
                .unwrap_or_default();
            // A subject the review's bound cut ends marked as cut.
            let cut = if advisory.get("subject_truncated") == Some(&Value::Bool(true)) {
                "\u{2026}"
            } else {
                ""
            };
            let subject = advisory
                .get("subject")
                .and_then(Value::as_str)
                .map(|subject| format!(": {}{cut}", escape_bytes(subject.as_bytes())))
                .unwrap_or_default();
            writeln!(
                streams.stdout,
                "note {} {}{subject} (line {line})",
                text(advisory, "kind"),
                text(advisory, "detail"),
            )?;
        }
        for (member, one, many) in [
            ("diagnostics_omitted", "diagnostic", "diagnostics"),
            ("advisories_omitted", "advisory", "advisories"),
        ] {
            // The counts by code or kind, added up: absent when the bound left none out.
            let count: u64 = command
                .get(member)
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(|counts| counts.values().filter_map(Value::as_u64))
                .sum();
            match count {
                0 => {}
                1 => writeln!(streams.stdout, "1 more {one} isn't listed")?,
                _ => writeln!(streams.stdout, "{count} more {many} aren't listed")?,
            }
        }
    }
    if let Some(source) = result.get("source").and_then(Value::as_object) {
        writeln!(
            streams.stdout,
            "source at revision {}:",
            text(source, "full_file_revision")
        )?;
        let content = text(source, "content");
        match text(source, "encoding") {
            "utf8" => {
                let rendered = escape_bytes(content.as_bytes());
                streams.stdout.write_all(rendered.as_bytes())?;
                if !rendered.ends_with('\n') {
                    writeln!(streams.stdout)?;
                }
            }
            _ => writeln!(
                streams.stdout,
                "[{} bytes that aren't UTF-8; --json carries them in base64]",
                source.get("size").and_then(Value::as_u64).unwrap_or(0)
            )?,
        }
    }
    if let Some(revisions) = result.get("revisions").and_then(Value::as_object) {
        writeln!(streams.stdout, "revisions:")?;
        for revision in items(revisions) {
            let approved = if revision.get("approved").and_then(Value::as_bool) == Some(true) {
                "\tapproved"
            } else {
                ""
            };
            writeln!(
                streams.stdout,
                "{}\t{}\t{}{approved}",
                text(revision, "observed_at"),
                text(revision, "origin"),
                text(revision, "full_file_revision")
            )?;
        }
        more(revisions, streams)?;
    }
    if let Some(graph) = result.get("graph").and_then(Value::as_object) {
        writeln!(streams.stdout, "steps:")?;
        for line in outline(graph) {
            writeln!(streams.stdout, "{line}")?;
        }
    }
    if let Some(dependents) = result.get("dependents").and_then(Value::as_object) {
        writeln!(streams.stdout, "used by:")?;
        for dependent in items(dependents) {
            let flow = dependent
                .get("flow")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            writeln!(
                streams.stdout,
                "{}/{}\t{}\t{}",
                text(&flow, "root"),
                text(&flow, "name"),
                text(dependent, "review_state"),
                names(dependent.get("steps")).unwrap_or_else(|| "-".to_owned())
            )?;
        }
        more(dependents, streams)?;
    }
    Ok(())
}

/// The names a list holds, joined; none for an empty or absent list.
fn names(list: Option<&Value>) -> Option<String> {
    let names: Vec<&str> = list?.as_array()?.iter().filter_map(Value::as_str).collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// A flow's graph as a numbered outline: one line per step, service and scope in `steps` order,
/// a scope's members indented under it and numbered within it, each with its child's name, the
/// child's ID when composition resolves none, and the steps it follows.
fn outline(graph: &Map<String, Value>) -> Vec<String> {
    let child_name = |id: &str| -> String {
        graph
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|child| child.get("command_id").and_then(Value::as_str) == Some(id))
            .and_then(|child| child.get("name").and_then(Value::as_str))
            .unwrap_or(id)
            .to_owned()
    };
    let mut lines = Vec::new();
    let mut top = 0;
    let mut inner = 0;
    for step in graph
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        let number = if step.get("scope").and_then(Value::as_str).is_some() {
            inner += 1;
            format!("   {top}.{inner}")
        } else {
            top += 1;
            inner = 0;
            top.to_string()
        };
        let runs = match step.get("child").and_then(Value::as_str) {
            Some(child) => format!(" {}", child_name(child)),
            None => String::new(),
        };
        let after = names(step.get("follows"))
            .map(|follows| format!(" after {follows}"))
            .unwrap_or_default();
        lines.push(format!(
            "{number}. {} ({}){runs}{after}",
            text(step, "step"),
            text(step, "kind")
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A static note is one line with its kind, detail, subject and line, and a
    /// credential-looking literal has no subject to write.
    #[test]
    fn show_writes_one_line_per_static_note() {
        let result = json!({"command": {
            "id": null, "name": "noisy", "root": "fixtures",
            "advisories": [
                {"kind": "remote_host", "detail": "url", "subject": "api.example.com",
                 "span": {"source": "fixtures/noisy.md",
                          "start": {"line": 17, "column": 1, "offset": 0},
                          "end": {"line": 17, "column": 2, "offset": 1}}},
                {"kind": "credential_literal", "detail": "github_token", "subject": null,
                 "span": {"source": "fixtures/noisy.md",
                          "start": {"line": 18, "column": 1, "offset": 2},
                          "end": {"line": 18, "column": 2, "offset": 3}}}
            ]
        }});
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut input: &[u8] = b"";
        render_show(
            result.as_object().unwrap(),
            &mut Streams {
                stdin: &mut input,
                stdout: &mut out,
                stderr: &mut err,
            },
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("note remote_host url: api.example.com (line 17)\n"),
            "{text}"
        );
        assert!(
            text.contains("note credential_literal github_token (line 18)\n"),
            "{text}"
        );
        assert!(!text.contains("listed"), "{text}");
    }

    /// A review the runtime's bound cut says so: a cut subject ends marked as cut, and a line
    /// counts what each list left out.
    #[test]
    fn show_says_what_the_reviews_bound_left_out() {
        let result = json!({"command": {
            "id": null, "name": "noisy", "root": "fixtures",
            "advisories": [
                {"kind": "file_delete", "detail": "rm", "subject": "aaaa", "subject_truncated": true,
                 "span": {"source": "fixtures/noisy.md",
                          "start": {"line": 17, "column": 1, "offset": 0},
                          "end": {"line": 17, "column": 2, "offset": 1}}}
            ],
            "diagnostics_omitted": {"agent_write_mode": 1000, "agent_cli_output_uncaptured": 200},
            "advisories_omitted": {"file_delete": 1}
        }});
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut input: &[u8] = b"";
        render_show(
            result.as_object().unwrap(),
            &mut Streams {
                stdin: &mut input,
                stdout: &mut out,
                stderr: &mut err,
            },
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains(
                "note file_delete rm: aaaa\u{2026} (line 17)\n\
                 1200 more diagnostics aren't listed\n\
                 1 more advisory isn't listed\n"
            ),
            "{text}"
        );
    }
}
