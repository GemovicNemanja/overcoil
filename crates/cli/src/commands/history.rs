//! `overcoil history` (`spec/protocol/cli.md`): one `history.list` page of the records the
//! principal may read, newest first.

use std::io;

use serde_json::{Map, Value};

use overcoil_protocol::ops::{
    HistoryListParams, OperationName, Page, ResultFileState, RunState, TaskOutcome, TaskStatus,
};

use crate::Streams;
use crate::args::HistoryArgs;
use crate::client;
use crate::commands::run::{Context, escape_bytes, session};
use crate::document::Outcome;

/// `history [--command <command>] [--kind <kind>]... [--limit <n>] [--cursor <c>]`. Options not
/// given are left out, so the runtime's defaults apply.
pub async fn list(args: &HistoryArgs, context: &Context) -> Outcome {
    let params = HistoryListParams {
        kinds: (!args.kinds.is_empty()).then(|| args.kinds.clone()),
        command: args.command.clone().map(Some),
        since: None,
        until: None,
        page: page(args.limit, args.cursor.as_deref()),
    };
    match client::to_map(&params) {
        Ok(params) => call(context, "history", OperationName::HistoryList, params).await,
        Err(error) => Outcome::error("history", error.into_error()),
    }
}

/// The page parameter for `--limit` and `--cursor`, or none when neither is given.
pub(crate) fn page(limit: Option<u64>, cursor: Option<&str>) -> Option<Page> {
    (limit.is_some() || cursor.is_some()).then(|| Page {
        limit,
        cursor: cursor.map(|cursor| Some(cursor.to_owned())),
    })
}

/// Sends one operation and reports its result unchanged.
pub(crate) async fn call(
    context: &Context,
    command: &str,
    op: OperationName,
    params: Map<String, Value>,
) -> Outcome {
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error(command, error),
    };
    match session.connection.call(op.as_str(), params, None).await {
        Ok(response) => Outcome::ok(command, response.result.unwrap_or_default()),
        Err(error) => Outcome::error(command, error.into_error()),
    }
}

pub(crate) fn text<'a>(value: &'a Map<String, Value>, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("-")
}

/// The items of a listing.
pub(crate) fn items(result: &Map<String, Value>) -> impl Iterator<Item = &Map<String, Value>> {
    result
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

/// Says on stderr how to ask for the next page, when there is one.
pub(crate) fn more(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    if let Some(cursor) = result.get("next_cursor").and_then(Value::as_str) {
        writeln!(streams.stderr, "more entries follow: --cursor {cursor}")?;
    }
    Ok(())
}

/// What Overcoil saw of a run, in the row words of `spec/design/core-screens.md` (run outcomes),
/// the words the app's rows use.
fn process_words(state: RunState) -> &'static str {
    match state {
        RunState::Requested | RunState::Queued | RunState::Starting => "Waiting to start",
        RunState::AwaitingConfirmation => "Waiting for you",
        RunState::Running => "Running",
        RunState::Succeeded => "Finished",
        RunState::Failed => "Failed",
        RunState::Cancelled => "Cancelled",
        RunState::TimedOut => "Timed out",
        RunState::InterruptedUnknown => "Interrupted",
        RunState::Rejected => "Didn\u{2019}t start",
    }
}

/// What the routine reports of its task, in the same table's row words: a missing result file is
/// no report and an invalid one a report that couldn't be read, whatever status the record
/// carries. A flow's composed outcome reads as its result step's report.
fn task_words(outcome: &TaskOutcome) -> &'static str {
    let reported = matches!(
        outcome.result_file,
        ResultFileState::Valid | ResultFileState::Composed
    );
    match (outcome.result_file, outcome.status) {
        (ResultFileState::Invalid, _) => "report unreadable",
        (_, Some(TaskStatus::Complete)) if reported => "reports done",
        (_, Some(TaskStatus::Incomplete)) if reported => "reports incomplete",
        (_, Some(TaskStatus::Failed)) if reported => "reports failed",
        _ => "no report",
    }
}

/// A run entry's two outcomes as the app's rows say them, never merged into one word: what
/// Overcoil saw, then what the routine reports when its process ran ("Finished \u{b7} no
/// report"). None for another kind of entry, or a state this CLI doesn't know.
fn run_outcomes(entry: &Map<String, Value>) -> Option<String> {
    if entry.get("kind").and_then(Value::as_str) != Some("run") {
        return None;
    }
    let state = entry.get("state").and_then(Value::as_str)?;
    let state = RunState::ALL
        .iter()
        .copied()
        .find(|known| known.as_str() == state)?;
    let task = entry
        .get("task_outcome")
        .cloned()
        .and_then(|outcome| serde_json::from_value::<TaskOutcome>(outcome).ok());
    Some(match task {
        Some(task) => format!("{} \u{b7} {}", process_words(state), task_words(&task)),
        None => process_words(state).to_owned(),
    })
}

/// `history` in human mode: one line per entry with when, what kind, its state and its summary,
/// then the person's note on a rejected revision, with control characters escaped. A run's state
/// is its two outcomes in the app's words.
pub fn render(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for entry in items(result) {
        let state = run_outcomes(entry).unwrap_or_else(|| text(entry, "state").to_owned());
        writeln!(
            streams.stdout,
            "{}\t{}\t{}\t{}",
            text(entry, "at"),
            text(entry, "kind"),
            state,
            text(entry, "summary")
        )?;
        if let Some(note) = entry.get("note").and_then(Value::as_str) {
            writeln!(streams.stdout, "\tnote: {}", escape_bytes(note.as_bytes()))?;
        }
    }
    more(result, streams)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_rejected_proposal_shows_the_persons_note_with_control_characters_escaped() {
        let result = json!({
            "items": [
                {"at": "2026-09-15T09:05:00.000Z", "kind": "proposal", "state": "rejected",
                 "summary": "Proposal draft was rejected.", "note": "Print two words.\u{1b}[2J"},
                {"at": "2026-09-15T09:04:00.000Z", "kind": "run", "state": "failed",
                 "summary": "Run of draft failed with exit code 3.", "note": null}
            ],
            "next_cursor": null
        });
        let (mut stdin, mut stdout, mut stderr) = (&b""[..], Vec::new(), Vec::new());
        let mut streams = Streams {
            stdin: &mut stdin,
            stdout: &mut stdout,
            stderr: &mut stderr,
        };
        render(result.as_object().unwrap(), &mut streams).unwrap();
        let text = String::from_utf8(stdout).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines[1].starts_with("\tnote: Print two words."), "{text}");
        assert!(!text.contains('\u{1b}'), "{text}");
    }

    /// A run's line says what Overcoil saw and what the routine reports apart, so a run whose
    /// process finished and that left no report never reads as one that succeeded.
    #[test]
    fn a_runs_line_says_both_outcomes_apart() {
        let result = json!({
            "items": [
                {"at": "2026-10-14T08:00:00.000Z", "kind": "run", "state": "succeeded",
                 "summary": "Run of print-message finished.", "note": null,
                 "task_outcome": {"status": null, "result_file": "missing"}},
                {"at": "2026-10-14T07:00:00.000Z", "kind": "run", "state": "succeeded",
                 "summary": "Run of draft finished.", "note": null,
                 "task_outcome": {"status": "incomplete", "result_file": "valid"}},
                {"at": "2026-10-14T06:00:00.000Z", "kind": "run", "state": "rejected",
                 "summary": "Run of draft was rejected: not_approved.", "note": null,
                 "task_outcome": null},
                {"at": "2026-10-14T05:00:00.000Z", "kind": "proposal", "state": "approved",
                 "summary": "Proposal draft was approved.", "note": null}
            ],
            "next_cursor": null
        });
        let (mut stdin, mut stdout, mut stderr) = (&b""[..], Vec::new(), Vec::new());
        let mut streams = Streams {
            stdin: &mut stdin,
            stdout: &mut stdout,
            stderr: &mut stderr,
        };
        render(result.as_object().unwrap(), &mut streams).unwrap();
        let text = String::from_utf8(stdout).unwrap();
        let states: Vec<&str> = text
            .lines()
            .map(|line| line.split('\t').nth(2).unwrap())
            .collect();
        assert_eq!(
            states,
            [
                "Finished \u{b7} no report",
                "Finished \u{b7} reports incomplete",
                "Didn\u{2019}t start",
                "approved"
            ]
        );
        assert!(!text.contains("succeeded"), "{text}");
    }

    /// The words are the app's, for every state and every report.
    #[test]
    fn the_words_are_the_apps() {
        use overcoil_app::core::{labels, strings};
        for state in RunState::ALL.iter().copied() {
            assert_eq!(
                process_words(state),
                labels::run_outcome_words(state, None).0,
                "{state:?}"
            );
        }
        for result_file in ResultFileState::ALL.iter().copied() {
            for status in [
                None,
                Some(TaskStatus::Complete),
                Some(TaskStatus::Incomplete),
                Some(TaskStatus::Failed),
            ] {
                let outcome = TaskOutcome {
                    outputs_accepted: None,
                    status,
                    result_file,
                };
                assert_eq!(
                    task_words(&outcome),
                    labels::task_outcome_words(&outcome).1,
                    "{outcome:?}"
                );
            }
        }
        assert_eq!(strings::SOURCE_SEPARATOR, " \u{b7} ");
    }
}
