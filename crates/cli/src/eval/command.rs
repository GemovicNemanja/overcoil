//! The `overcoil-eval` command line: `serve`, `live` and `score`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use super::live::{self, Options};
use super::report::report;
use super::score::score;
use super::tasks::task_set;
use super::transcript::Transcript;
use crate::Streams;

/// The usage text.
pub const HELP: &str = "\
Usage:
  overcoil-eval serve --client <name> --transcript <file>
      Serve MCP on stdio as the enrolled client, recording every message.
  overcoil-eval live --agent-command <command> --client <name> --root <root> --out <dir>
                     [--label <text>] [--model <text>] [--trials <n>] [--task <id>]...
                     [--time-limit <seconds>]
      Run the task set against the agent command and write the report to <dir>/report.json.
  overcoil-eval score [--label <text>] [--model <text>] <transcript.json>...
      Score recorded transcripts and write the report to stdout.
";

/// The default time an agent command gets for one trial.
pub const DEFAULT_TIME_LIMIT: Duration = Duration::from_secs(900);

fn usage(streams: &mut Streams<'_>, message: &str) -> i32 {
    let _ = writeln!(streams.stderr, "overcoil-eval: {message}\n\n{HELP}");
    2
}

/// Options and their values, and the operands, of one subcommand. Every option takes a value.
struct Parsed {
    options: Vec<(String, String)>,
    operands: Vec<String>,
}

impl Parsed {
    fn one(&self, name: &str) -> Option<String> {
        self.options
            .iter()
            .rev()
            .find(|(option, _)| option == name)
            .map(|(_, value)| value.clone())
    }

    fn all(&self, name: &str) -> Vec<String> {
        self.options
            .iter()
            .filter(|(option, _)| option == name)
            .map(|(_, value)| value.clone())
            .collect()
    }
}

fn parse(arguments: &[String], allowed: &[&str]) -> Result<Parsed, String> {
    let mut parsed = Parsed {
        options: Vec::new(),
        operands: Vec::new(),
    };
    let mut iter = arguments.iter();
    while let Some(argument) = iter.next() {
        if let Some(name) = argument.strip_prefix("--") {
            if !allowed.contains(&name) {
                return Err(format!("unknown option --{name}"));
            }
            let value = iter
                .next()
                .ok_or_else(|| format!("--{name} needs a value"))?;
            parsed.options.push((name.to_owned(), value.clone()));
        } else {
            parsed.operands.push(argument.clone());
        }
    }
    Ok(parsed)
}

/// Runs one `overcoil-eval` command line. `server_program` is this executable, which a live
/// run's MCP configuration starts as the server.
pub fn main(
    argv: &[OsString],
    support: Result<PathBuf, String>,
    server_program: PathBuf,
    streams: &mut Streams<'_>,
) -> i32 {
    let Some(arguments) = argv
        .iter()
        .map(|argument| argument.to_str().map(str::to_owned))
        .collect::<Option<Vec<String>>>()
    else {
        return usage(streams, "arguments must be UTF-8");
    };
    let Some((subcommand, rest)) = arguments.split_first() else {
        return usage(streams, "a subcommand is required");
    };
    match subcommand.as_str() {
        "serve" => {
            let parsed = match parse(rest, &["client", "transcript"]) {
                Ok(parsed) => parsed,
                Err(message) => return usage(streams, &message),
            };
            let (Some(client), Some(transcript), true) = (
                parsed.one("client"),
                parsed.one("transcript"),
                parsed.operands.is_empty(),
            ) else {
                return usage(streams, "serve takes --client and --transcript");
            };
            live::serve(support, client, &PathBuf::from(transcript), streams)
        }
        "live" => {
            let parsed = match parse(
                rest,
                &[
                    "agent-command",
                    "client",
                    "root",
                    "out",
                    "label",
                    "model",
                    "trials",
                    "task",
                    "time-limit",
                ],
            ) {
                Ok(parsed) => parsed,
                Err(message) => return usage(streams, &message),
            };
            let (Some(agent_command), Some(client), Some(root), Some(out), true) = (
                parsed.one("agent-command"),
                parsed.one("client"),
                parsed.one("root"),
                parsed.one("out"),
                parsed.operands.is_empty(),
            ) else {
                return usage(
                    streams,
                    "live takes --agent-command, --client, --root and --out",
                );
            };
            let trials = match parsed.one("trials").map(|value| value.parse::<u32>()) {
                None => 1,
                Some(Ok(trials)) if trials > 0 => trials,
                Some(_) => return usage(streams, "--trials takes a positive integer"),
            };
            let time_limit = match parsed.one("time-limit").map(|value| value.parse::<u64>()) {
                None => DEFAULT_TIME_LIMIT,
                Some(Ok(seconds)) if seconds > 0 => Duration::from_secs(seconds),
                Some(_) => {
                    return usage(streams, "--time-limit takes a positive number of seconds");
                }
            };
            let set = match task_set() {
                Ok(set) => set,
                Err(error) => {
                    let _ = writeln!(streams.stderr, "overcoil-eval: {error}");
                    return 1;
                }
            };
            let options = Options {
                agent_command,
                client,
                root,
                label: parsed.one("label"),
                model: parsed.one("model"),
                trials,
                tasks: parsed.all("task"),
                out: PathBuf::from(out),
                time_limit,
                server_program,
            };
            match live::run(&options, support, &set, streams.stderr) {
                Ok(report) => {
                    let summary = &report.summary;
                    let _ = writeln!(
                        streams.stdout,
                        "{} of {} trials over {} tasks succeeded within {} repairs; target {}.",
                        summary.successes,
                        summary.trials,
                        summary.tasks,
                        report.repair_limit,
                        if summary.target.met { "met" } else { "not met" },
                    );
                    0
                }
                Err(error) => {
                    let _ = writeln!(streams.stderr, "overcoil-eval: {error}");
                    1
                }
            }
        }
        "score" => {
            let parsed = match parse(rest, &["label", "model"]) {
                Ok(parsed) => parsed,
                Err(message) => return usage(streams, &message),
            };
            if parsed.operands.is_empty() {
                return usage(streams, "score takes at least one transcript");
            }
            let set = match task_set() {
                Ok(set) => set,
                Err(error) => {
                    let _ = writeln!(streams.stderr, "overcoil-eval: {error}");
                    return 1;
                }
            };
            let mut scores = Vec::new();
            for path in &parsed.operands {
                let scored = std::fs::read(path)
                    .map_err(|error| error.to_string())
                    .and_then(|bytes| {
                        serde_json::from_slice::<Transcript>(&bytes)
                            .map_err(|error| error.to_string())
                    })
                    .and_then(|transcript| {
                        score(&set, &transcript).map_err(|error| error.to_string())
                    });
                match scored {
                    Ok(scored) => scores.push(scored),
                    Err(error) => {
                        let _ = writeln!(streams.stderr, "overcoil-eval: {path}: {error}");
                        return 1;
                    }
                }
            }
            let report = report(&set, parsed.one("label"), parsed.one("model"), scores);
            match serde_json::to_writer_pretty(&mut *streams.stdout, &report) {
                Ok(()) => {
                    let _ = streams.stdout.write_all(b"\n");
                    0
                }
                Err(error) => {
                    let _ = writeln!(streams.stderr, "overcoil-eval: {error}");
                    1
                }
            }
        }
        "--help" | "help" => {
            let _ = streams.stdout.write_all(HELP.as_bytes());
            0
        }
        other => usage(streams, &format!("unknown subcommand {other}")),
    }
}
