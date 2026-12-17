//! `overcoil log` (`spec/protocol/cli.md`, log): the runtime log's newest entries, through
//! `log.read`, or from the files themselves when no runtime answers
//! (`spec/storage/runtime-log.md`).

use std::io;
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use overcoil_protocol::ops::{LogReadParams, OperationName};
use overcoil_runtime::runtime_log;

use crate::Streams;
use crate::args::LogArgs;
use crate::client;
use crate::commands::history::{call, text};
use crate::commands::run::{Context, escape_bytes};
use crate::document::Outcome;

const COMMAND: &str = "log";

/// What `log` read, and from where.
pub struct Read {
    pub outcome: Outcome,
    /// The folder whose files were read because no runtime answered; none when the runtime
    /// answered.
    pub from_files: Option<PathBuf>,
}

/// The parameters `log.read` takes from the options; options not given are left out.
pub fn params(args: &LogArgs) -> LogReadParams {
    LogReadParams {
        lines: args.lines,
        min_level: args.level,
        events: (!args.events.is_empty()).then(|| args.events.clone()),
        since: args.since.clone().map(Some),
    }
}

/// `log [--lines <n>] [--level <level>] [--event <event>]... [--since <time>]`. When the
/// connection fails with `runtime_unavailable`, the files of the folder the runtime serving this
/// support directory writes are read instead, with the same filters.
pub async fn read(args: &LogArgs, context: &Context) -> Read {
    let params = params(args);
    let sent = match client::to_map(&params) {
        Ok(sent) => sent,
        Err(error) => {
            return Read {
                outcome: Outcome::error(COMMAND, error.into_error()),
                from_files: None,
            };
        }
    };
    let outcome = call(context, COMMAND, OperationName::LogRead, sent).await;
    let unavailable = matches!(&outcome.body, Err(error) if error.code == "runtime_unavailable");
    let Some(support) = context.support.as_ref().ok().filter(|_| unavailable) else {
        return Read {
            outcome,
            from_files: None,
        };
    };
    let dir = match overcoil_runtime::platform::login_user() {
        Ok(user) => runtime_log::log_dir(support, &user),
        Err(_) => support.join("logs"),
    };
    Read {
        outcome: read_files(&dir, &params),
        from_files: Some(dir),
    }
}

/// The files of `dir` read as `log.read` reads them, refusing what it would refuse.
pub fn read_files(dir: &std::path::Path, params: &LogReadParams) -> Outcome {
    let max = runtime_log::READ_LINES_MAX;
    if params
        .lines
        .is_some_and(|lines| !(1..=max).contains(&lines))
    {
        return Outcome::error(
            COMMAND,
            crate::registry::error(
                "invalid_params",
                "lines is between 1 and 1000.",
                Some("/params/lines"),
                json!({}),
            ),
        );
    }
    let result = runtime_log::read(dir, params);
    match serde_json::to_value(&result) {
        Ok(Value::Object(result)) => Outcome::ok(COMMAND, result),
        _ => Outcome::ok(COMMAND, Map::new()),
    }
}

/// Human mode: one line per entry, its time, level, event, code or `-`, message and each ID as
/// `<name>=<id>`, with control characters escaped; a line on stderr when older entries were left
/// out.
pub fn render(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let entries = result
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object);
    for entry in entries {
        let code = entry.get("code").and_then(Value::as_str).unwrap_or("-");
        let mut line = format!(
            "{}\t{}\t{}\t{}\t{}",
            text(entry, "at"),
            text(entry, "level"),
            text(entry, "event"),
            code,
            text(entry, "message"),
        );
        if let Some(ids) = entry.get("ids").and_then(Value::as_object) {
            for (name, id) in ids {
                if let Some(id) = id.as_str() {
                    line.push_str(&format!("\t{name}={id}"));
                }
            }
        }
        writeln!(streams.stdout, "{}", escape_bytes(line.as_bytes()))?;
    }
    if result.get("truncated").and_then(Value::as_bool) == Some(true) {
        writeln!(
            streams.stderr,
            "older entries are left out: --lines asks for more"
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_fixtures::Manifest;

    fn rendered(result: &Value) -> (String, String) {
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

    fn example() -> Value {
        let manifest = Manifest::load("protocol", "examples").unwrap();
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == "log-read")
            .unwrap();
        case.expected().unwrap()["response"]["result"].clone()
    }

    #[test]
    fn each_entry_is_one_line_with_its_ids_and_truncation_goes_to_stderr() {
        let (stdout, stderr) = rendered(&example());
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines.len(), 3, "{stdout}");
        assert_eq!(
            lines[0],
            "2026-09-15T08:40:00.000Z\twarning\tproblem_recorded\tnot_approved\tA run_rejected problem was recorded.\tproblem_id=prb_01j8x4c0b2c4d6e8f0g2h4j6k8"
        );
        assert!(lines[2].contains("\tpanic\t-\t"), "{}", lines[2]);
        assert_eq!(
            stderr,
            "older entries are left out: --lines asks for more\n"
        );
    }

    #[test]
    fn a_control_character_in_a_message_is_escaped() {
        let mut result = example();
        result["entries"][0]["message"] = json!("It said \u{1b}[2J.");
        result["truncated"] = json!(false);
        let (stdout, stderr) = rendered(&result);
        assert!(stdout.contains("It said \\x1B[2J."), "{stdout}");
        assert_eq!(stderr, "");
    }

    #[test]
    fn the_options_given_are_the_parameters_sent() {
        let args = LogArgs {
            lines: Some(5),
            level: Some(overcoil_protocol::ops::LogLevel::Error),
            events: vec![overcoil_protocol::ops::LogEvent::Panic],
            since: Some("2026-09-15T08:40:00Z".to_owned()),
        };
        assert_eq!(
            serde_json::to_value(params(&args)).unwrap(),
            json!({"lines": 5, "min_level": "error", "events": ["panic"], "since": "2026-09-15T08:40:00Z"})
        );
        assert_eq!(
            serde_json::to_value(params(&LogArgs::default())).unwrap(),
            json!({})
        );
    }
}
