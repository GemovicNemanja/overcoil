//! `overcoil problems` and `overcoil problems show` (`spec/protocol/cli.md`): the problem log the
//! principal may read, newest first, and one problem. Both read only; what a problem asks of the
//! person, they decide in the app.

use std::io;

use serde_json::{Map, Value, json};

use overcoil_protocol::ops::{OperationName, ProblemListParams, ProblemState};

use crate::Streams;
use crate::args::ProblemsArgs;
use crate::client;
use crate::commands::history::{call, items, more, page, text};
use crate::commands::run::{Context, escape_bytes};
use crate::document::Outcome;

/// Every member of a problem, in the order `spec/protocol/operations.schema.json` lists them,
/// which `show` writes one per line.
const MEMBERS: &[&str] = &[
    "problem_id",
    "kind",
    "recorded_at",
    "command",
    "run_id",
    "flow_step",
    "occurrence",
    "decision",
    "code",
    "reason",
    "message",
    "field",
    "details",
    "next_step",
    "failure",
    "resolved_at",
    "resolved_by",
];

/// `problems [--command <command>] [--kind <kind>]... [--all] [--limit <n>] [--cursor <c>]`.
/// Without `--all` it asks for the open problems, with it for every one.
pub async fn list(args: &ProblemsArgs, context: &Context) -> Outcome {
    let params = ProblemListParams {
        kinds: (!args.kinds.is_empty()).then(|| args.kinds.clone()),
        command: args.command.clone().map(Some),
        state: Some(if args.all {
            ProblemState::All
        } else {
            ProblemState::Open
        }),
        page: page(args.limit, args.cursor.as_deref()),
    };
    match client::to_map(&params) {
        Ok(params) => call(context, "problems", OperationName::ProblemList, params).await,
        Err(error) => Outcome::error("problems", error.into_error()),
    }
}

/// `problems show <problem>`.
pub async fn show(problem_id: &str, context: &Context) -> Outcome {
    let params = match json!({"problem_id": problem_id}) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    call(context, "problems show", OperationName::ProblemShow, params).await
}

/// A command summary as `root/name`, or `-` for a problem about no command.
fn command_words(problem: &Map<String, Value>) -> String {
    match problem.get("command").and_then(Value::as_object) {
        Some(command) => format!("{}/{}", text(command, "root"), text(command, "name")),
        None => "-".to_owned(),
    }
}

/// Whether a problem is open or resolved, and by what: `open`, or `resolved` and its
/// `resolved_by` after a middle dot ("resolved \u{b7} approved").
fn standing(problem: &Map<String, Value>) -> String {
    match problem.get("resolved_at") {
        None | Some(Value::Null) => "open".to_owned(),
        Some(_) => match problem.get("resolved_by").and_then(Value::as_str) {
            Some(by) => format!("resolved \u{b7} {by}"),
            None => "resolved".to_owned(),
        },
    }
}

/// `problems` in human mode: one line per problem with when, what kind, which command, its code
/// or, without one, its reason, whether it is open or resolved and by what, and the runtime's
/// message, then for an open problem the next step's text and command below it when it has one,
/// with control characters escaped; the next cursor goes to stderr.
pub fn render_list(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for problem in items(result) {
        let why = problem
            .get("code")
            .and_then(Value::as_str)
            .or_else(|| problem.get("reason").and_then(Value::as_str))
            .unwrap_or("-");
        let standing = standing(problem);
        writeln!(
            streams.stdout,
            "{}\t{}\t{}\t{}\t{}\t{}",
            text(problem, "recorded_at"),
            text(problem, "kind"),
            escape_bytes(command_words(problem).as_bytes()),
            why,
            standing,
            escape_bytes(text(problem, "message").as_bytes())
        )?;
        // A resolved problem asks nothing more of anyone.
        if standing != "open" {
            continue;
        }
        if let Some(next) = problem.get("next_step").and_then(Value::as_object) {
            let words = escape_bytes(text(next, "text").as_bytes());
            match next.get("command").and_then(Value::as_str) {
                Some(command) => writeln!(
                    streams.stdout,
                    "\tnext step: {words} ({})",
                    escape_bytes(command.as_bytes())
                )?,
                None => writeln!(streams.stdout, "\tnext step: {words}")?,
            }
        }
    }
    more(result, streams)
}

/// `problems show` in human mode: every member of the problem on its own line, text as it is
/// with control characters escaped, `-` for null and any other value as JSON, which escapes them.
pub fn render_show(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let Some(problem) = result.get("problem").and_then(Value::as_object) else {
        return Ok(());
    };
    for member in MEMBERS {
        let value = match problem.get(*member) {
            None | Some(Value::Null) => "-".to_owned(),
            Some(Value::String(text)) => escape_bytes(text.as_bytes()),
            Some(other) => other.to_string(),
        };
        writeln!(streams.stdout, "{member}: {value}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_fixtures::Manifest;

    fn rendered(
        render: fn(&Map<String, Value>, &mut Streams<'_>) -> io::Result<()>,
        result: &Value,
    ) -> (String, String) {
        let (mut stdin, mut stdout, mut stderr) = (&b""[..], Vec::new(), Vec::new());
        let mut streams = Streams {
            stdin: &mut stdin,
            stdout: &mut stdout,
            stderr: &mut stderr,
        };
        render(result.as_object().unwrap(), &mut streams).unwrap();
        (
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }

    /// The protocol example's result for `op`.
    fn example(name: &str) -> Value {
        let manifest = Manifest::load("protocol", "examples").unwrap();
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap();
        case.expected().unwrap()["response"]["result"].clone()
    }

    #[test]
    fn each_problem_is_one_line_with_its_next_step_below() {
        let (stdout, stderr) = rendered(render_list, &example("problem-list"));
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(
            lines,
            [
                "2026-09-15T10:04:00.000Z\tdecision_refused\tpersonal/log-report\tpresence_required\topen\tlog-report changed after you looked at it, so your Touch ID doesn\u{2019}t cover it.",
                "\tnext step: See the message.",
                "2026-09-15T09:30:00.000Z\toccurrence_blocked\tpersonal/log-report\tneeds_review\topen\tOccurrence of log-report was blocked: needs review.",
                // The example's failed run was resolved by a later success: it says so, and
                // asks nothing more.
                "2026-09-15T09:03:00.000Z\trun_failed\tpersonal/print-message\tfailed\tresolved \u{b7} later_success\tRun of print-message failed with exit code 2.",
            ]
        );
        assert_eq!(stderr, "");
    }

    #[test]
    fn a_next_steps_command_follows_its_text_and_the_cursor_goes_to_stderr() {
        let mut problem = example("problem-show")["problem"].clone();
        problem["message"] = json!("It said \u{1b}[2J.");
        problem["command"] = Value::Null;
        let (stdout, stderr) = rendered(
            render_list,
            &json!({"items": [problem], "next_cursor": "c-2"}),
        );
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(
            lines,
            [
                "2026-09-15T08:40:00.000Z\trun_rejected\t-\tnot_approved\topen\tIt said \\x1B[2J.",
                "\tnext step: Review the command in Overcoil. (overcoil review personal/print-message)",
            ]
        );
        assert_eq!(stderr, "more entries follow: --cursor c-2\n");
    }

    /// `problems --all` tells a resolved problem from an open one in its own column, with what
    /// resolved it, and gives a resolved problem no next step, since it asks nothing more.
    #[test]
    fn a_resolved_problem_says_so_and_by_what_with_no_next_step() {
        let open = example("problem-show")["problem"].clone();
        let mut approved = open.clone();
        approved["resolved_at"] = json!("2026-09-15T08:45:00.000Z");
        approved["resolved_by"] = json!("approved");
        let mut unnamed = open.clone();
        unnamed["resolved_at"] = json!("2026-09-15T08:46:00.000Z");
        let (stdout, _) = rendered(
            render_list,
            &json!({"items": [approved, unnamed, open], "next_cursor": null}),
        );
        let columns: Vec<Vec<&str>> = stdout
            .lines()
            .map(|line| line.split('\t').collect())
            .collect();
        assert_eq!(columns.len(), 4, "{stdout}");
        assert_eq!(columns[0][4], "resolved \u{b7} approved");
        assert_eq!(columns[1][4], "resolved");
        assert_eq!(columns[2][4], "open");
        assert_eq!(
            columns[3],
            [
                "",
                "next step: Review the command in Overcoil. (overcoil review personal/print-message)"
            ],
            "only the open problem has a next step"
        );
    }

    #[test]
    fn show_writes_every_member_in_the_schemas_order() {
        let result = example("problem-show");
        let (stdout, _) = rendered(render_show, &result);
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines.len(), MEMBERS.len(), "{stdout}");
        for (line, member) in lines.iter().zip(MEMBERS) {
            assert!(line.starts_with(&format!("{member}: ")), "{line}");
        }
        assert_eq!(lines[1], "kind: run_rejected");
        assert_eq!(lines[5], "flow_step: -");
        assert!(
            lines[3].contains("\"name\":\"print-message\""),
            "{}",
            lines[3]
        );
        // The members are exactly the schema's, so a member the schema gains can't go unwritten.
        let schema = overcoil_fixtures::spec_json("protocol/operations.schema.json").unwrap();
        let required: Vec<&str> = schema["$defs"]["problem"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|member| member.as_str().unwrap())
            .collect();
        assert_eq!(required, MEMBERS);
    }
}
