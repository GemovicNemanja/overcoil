//! `overcoil schedule list` and `schedule show` (`spec/protocol/cli.md`): read schedules.
//! Nothing here adds, enables, pauses, resumes or removes a schedule: a schedule is an entry of
//! its command's file, which `new` and `edit` write, and the person's decisions in the app turn
//! it on, pause it and resume it.

use std::io;

use serde_json::{Map, Value};

use overcoil_protocol::ops::OperationName;

use crate::Streams;
use crate::commands::history::{call, items, more, text};
use crate::commands::run::Context;
use crate::document::Outcome;

/// `schedule list [--command <command>]`.
pub async fn list(command: Option<&str>, context: &Context) -> Outcome {
    let mut params = Map::new();
    if let Some(command) = command {
        params.insert("command".to_owned(), Value::from(command));
    }
    call(
        context,
        "schedule list",
        OperationName::ScheduleList,
        params,
    )
    .await
}

/// `schedule show <schedule>`.
pub async fn show(schedule_id: &str, context: &Context) -> Outcome {
    let mut params = Map::new();
    params.insert("schedule_id".to_owned(), Value::from(schedule_id));
    call(
        context,
        "schedule show",
        OperationName::ScheduleShow,
        params,
    )
    .await
}

fn schedule_line(schedule: &Map<String, Value>) -> String {
    format!(
        "{}\t{}\t{}\tnext {}",
        text(schedule, "schedule_id"),
        text(schedule, "command_id"),
        text(schedule, "state"),
        text(schedule, "next_due_at"),
    )
}

fn occurrence_line(occurrence: &Map<String, Value>) -> String {
    let mut line = format!(
        "{}\t{}",
        text(occurrence, "due_at"),
        text(occurrence, "outcome")
    );
    if let Some(count) = occurrence.get("count").and_then(Value::as_u64)
        && count > 1
    {
        line.push_str(&format!(
            " {count} through {}",
            text(occurrence, "through_at")
        ));
    }
    for key in ["reason", "cause", "run_id"] {
        if let Some(value) = occurrence.get(key).and_then(Value::as_str) {
            line.push_str(&format!("\t{key}: {value}"));
        }
    }
    line
}

/// One step's forecast on a flow's schedule: the step, what it does, and for a blocked step the
/// verdict's reason.
fn forecast_line(forecast: &Map<String, Value>) -> String {
    let mut line = format!(
        "step {}\t{}",
        text(forecast, "step"),
        text(forecast, "forecast")
    );
    if let Some(reason) = forecast.get("reason").and_then(Value::as_str) {
        line.push_str(&format!("\treason: {reason}"));
    }
    line
}

/// `schedule list` in human mode: one line per schedule with its state and next due instant.
pub fn render_list(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for schedule in items(result) {
        writeln!(streams.stdout, "{}", schedule_line(schedule))?;
    }
    more(result, streams)
}

/// `schedule show` in human mode: the schedule, its timing, inputs and missed-run policy as
/// JSON, its overlap choice, absent reading as `block`, for a flow what each step does when the
/// schedule requests it, and its recent occurrences, newest first.
pub fn render_show(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    writeln!(streams.stdout, "{}", schedule_line(result))?;
    if let Some(schedule) = result.get("schedule").and_then(Value::as_object) {
        if let Some(cause) = schedule.get("cause").and_then(Value::as_str) {
            writeln!(streams.stdout, "cause: {cause}")?;
        }
        for key in ["timing", "inputs", "missed"] {
            writeln!(
                streams.stdout,
                "{key}: {}",
                schedule.get(key).cloned().unwrap_or(Value::Null)
            )?;
        }
        writeln!(
            streams.stdout,
            "overlap: {}",
            schedule
                .get("overlap")
                .and_then(Value::as_str)
                .unwrap_or("block")
        )?;
    }
    for forecast in result
        .get("step_forecasts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        writeln!(streams.stdout, "{}", forecast_line(forecast))?;
    }
    for occurrence in result
        .get("recent_occurrences")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        writeln!(streams.stdout, "{}", occurrence_line(occurrence))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_step_forecast_reads_as_one_line() {
        let blocked = json!({"step": "report", "forecast": "blocked", "reason": "step_grant"});
        assert_eq!(
            forecast_line(blocked.as_object().unwrap()),
            "step report\tblocked\treason: step_grant"
        );
        let offered = json!({"step": "remove", "forecast": "offered", "reason": null});
        assert_eq!(
            forecast_line(offered.as_object().unwrap()),
            "step remove\toffered"
        );
    }

    #[test]
    fn a_skipped_group_reads_as_one_line() {
        let occurrence = json!({"due_at": "2026-06-01T11:00:00Z", "outcome": "skipped",
            "count": 4, "through_at": "2026-06-01T14:00:00Z", "reason": "paused",
            "cause": "person", "run_id": null});
        assert_eq!(
            occurrence_line(occurrence.as_object().unwrap()),
            "2026-06-01T11:00:00Z\tskipped 4 through 2026-06-01T14:00:00Z\treason: paused\tcause: person"
        );
    }
}
