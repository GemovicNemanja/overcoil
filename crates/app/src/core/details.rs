//! What Copy details puts on the pasteboard (`spec/design/core-screens.md`, what Copy details
//! carries): everything a run's result can show, whole, as plain text that reads well in a chat.
//! The words are the window's own. A file's text is here only where the window shows it, so the
//! rule for a run given a secret or a sensitive input is the window's (`result::redacts`), step by
//! step; output is the runtime's, redacted before it was stored.

use std::collections::BTreeMap;

use overcoil_protocol::envelope::Chunk;
use overcoil_protocol::ops::{Run, RunState, StepRow, StepSettled};
use serde_json::Value as Json;

use crate::client::{ProtocolClient, ops};
use crate::document::output::log_lines;

use super::channel::ApprovalChannel;
use super::flow_run::FlowRunModel;
use super::model::{Model, ResultWindowModel};
use super::state::{OutputEntry, StepLineMark};
use super::windows::{lasted_words, who_started_result};
use super::{AppCore, labels, result, strings};

/// The most bytes Copy details carries. Only files' texts and output are cut to it, never the
/// facts, the summaries, the steps, why one failed or the links.
pub(crate) const MOST_BYTES: usize = 262_144;
/// The most of a failed step's last lines of output it carries.
const STEP_OUTPUT_LINES: usize = 40;
/// The most failed items of one step it lists.
const FAILED_ITEMS: usize = 20;

/// A failed step's run and its output, by run ID.
pub(crate) type Outputs = BTreeMap<String, Vec<Chunk>>;

/// A piece of the text: words that always stay, or lines a bound may cut.
enum Piece {
    Words(String),
    Lines(Cut),
}

/// Lines with how many of them the bound leaves out: the last ones for a file, the first ones for
/// output, whose newest lines matter.
struct Cut {
    lines: Vec<String>,
    /// Lines already left out before these.
    earlier: usize,
    keeps_last: bool,
    /// What the note of the lines left out starts with, as its lines do.
    indent: String,
}

impl Cut {
    /// The lines that fit `room`, whole, with how many were left out where they were.
    fn fitted(&self, room: &mut usize) -> String {
        let size = |line: &String| line.len() + 1;
        let mut kept = 0;
        let mut take = |line: &String| {
            let fits = size(line) <= *room;
            if fits {
                *room -= size(line);
                kept += 1;
            }
            fits
        };
        if self.keeps_last {
            let _ = self
                .lines
                .iter()
                .rev()
                .take_while(|line| take(line))
                .count();
        } else {
            let _ = self.lines.iter().take_while(|line| take(line)).count();
        }
        let left_out = self.lines.len() - kept + self.earlier;
        let note = |earlier| {
            let said = strings::details_lines_left_out(left_out, earlier);
            format!("{}{said}", self.indent)
        };
        let mut lines: Vec<String> = Vec::new();
        if self.keeps_last {
            lines.extend((left_out > 0).then(|| note(true)));
            lines.extend_from_slice(&self.lines[self.lines.len() - kept..]);
        } else {
            lines.extend_from_slice(&self.lines[..kept]);
            lines.extend((left_out > 0).then(|| note(false)));
        }
        lines.join("\n")
    }
}

fn words(text: impl Into<String>) -> Piece {
    Piece::Words(text.into())
}

/// `text` with every line `by` in, as it sits under a step.
fn indented(text: &str, by: &str) -> String {
    text.lines()
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("{by}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A run's output line by line, as the window writes it.
fn output_lines(chunks: &[Chunk]) -> Vec<String> {
    result::output_entries(chunks, "")
        .0
        .into_iter()
        .map(|entry| match entry {
            OutputEntry::Line { line, .. } => line.plain_text(),
            OutputEntry::Gap { text } => text,
        })
        .collect()
}

/// The instant `at` as "Dec 25, 2026 at 12:54" in `zone`, or in UTC, saying so, without one.
fn day_and_time(at: &str, zone: Option<&str>) -> Option<String> {
    let at = jiff::Timestamp::from_millisecond(overcoil_protocol::time::parse_time(at)?).ok()?;
    let form = "%b %-d, %Y at %H:%M";
    let zone = zone.and_then(|zone| jiff::tz::TimeZone::get(zone).ok());
    Some(match zone {
        Some(zone) => at.to_zoned(zone).strftime(form).to_string(),
        None => format!("{} {}", at.strftime(form), strings::DETAILS_UTC),
    })
}

/// The run's title, how it stands, when it started, who started it and how long it took, its ID,
/// and why it never started.
fn facts(model: &Model, open: &ResultWindowModel, zone: Option<&str>) -> Vec<Piece> {
    let run = &open.run;
    let record = &run.run;
    let refused = record.rejection.as_ref();
    let (word, _) = labels::run_words(record, refused.map(|refused| refused.code.as_str()));
    let line: Vec<String> = [
        Some(word.to_owned()),
        record
            .started_at
            .as_deref()
            .and_then(|started| day_and_time(started, zone)),
        who_started_result(model, run),
        lasted_words(record, model.now),
    ]
    .into_iter()
    .flatten()
    .collect();
    // A run made for one item is named by it first, then by its command.
    let mut pieces: Vec<Piece> = super::windows::run_label(record)
        .into_iter()
        .map(words)
        .collect();
    pieces.extend([
        words(log_lines(&run.title)),
        words(line.join(strings::SOURCE_SEPARATOR)),
        words(strings::details_run(&record.run_id)),
    ]);
    if let Some(refused) = refused.filter(|_| record.state == RunState::Rejected) {
        pieces.push(words(format!("\n{}", refused.message)));
    }
    pieces
}

/// The steps the window shows, in order: how each stands and how long it took, its summary or
/// while it runs the last line it wrote, and for one that failed why, how its process ended and its last lines of output.
fn steps(model: &Model, run: &Run, flow: &FlowRunModel, outputs: &Outputs) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for (index, row) in flow.shown_rows().enumerate() {
        let stands = flow.stands(run, row, model.now);
        let mut line = format!(
            "{}. {}: {}",
            index + 1,
            log_lines(&flow.step_title(model, &row.step)),
            stands.state()
        );
        // A step that ran says how long; one that didn't took no time of its own.
        if row.settled == Some(StepSettled::Ran)
            && let Some(seconds) = super::cleanup::took(row)
        {
            line.push_str(strings::SOURCE_SEPARATOR);
            line.push_str(&strings::result_took(seconds));
        }
        pieces.push(words(line));
        let summary = row
            .run_id
            .as_ref()
            .and_then(|id| flow.results.get(id))
            .and_then(result::reported)
            .and_then(result::summary)
            .map(|summary| log_lines(&summary));
        if let Some(summary) = &summary {
            pieces.push(words(indented(summary, "   ")));
        }
        if let Some((line, age)) = flow.latest_line(model, run, row) {
            let age = age.map(|age| format!("{}{age}", strings::SOURCE_SEPARATOR));
            pieces.push(words(format!("   {line}{}", age.unwrap_or_default())));
        }
        if stands.mark != StepLineMark::Failed {
            continue;
        }
        let failed = flow.failed_inside(row);
        if failed.is_empty() {
            failure(flow, row, summary.as_deref(), "   ", outputs, &mut pieces);
            continue;
        }
        for inner in failed.iter().take(FAILED_ITEMS) {
            // An item is named by its place alone: its label can hold what the flow was given.
            let name = inner.items.last().map_or_else(
                || log_lines(&flow.step_title(model, &inner.step)),
                |item| {
                    let item = strings::item_label(None, *item);
                    if inner.step == row.step {
                        item
                    } else {
                        let step = log_lines(&flow.step_title(model, &inner.step));
                        format!("{step}, {item}")
                    }
                },
            );
            pieces.push(words(format!("   {name}: {}", strings::STEP_FAILED)));
            failure(flow, inner, None, "      ", outputs, &mut pieces);
        }
        if failed.len() > FAILED_ITEMS {
            let more = strings::details_more_failed(failed.len() - FAILED_ITEMS);
            pieces.push(words(format!("   {more}")));
        }
    }
    pieces
}

/// Why a step failed, its exit code or signal when its process is what failed, and the last lines
/// its run wrote.
fn failure(
    flow: &FlowRunModel,
    row: &StepRow,
    summary: Option<&str>,
    by: &str,
    outputs: &Outputs,
    pieces: &mut Vec<Piece>,
) {
    let (_, reason) = flow.failure(row);
    let reason = reason.map(|reason| log_lines(&reason));
    if let Some(reason) = reason.as_deref().filter(|reason| Some(*reason) != summary) {
        pieces.push(words(indented(reason, by)));
    }
    let Some(run_id) = &row.run_id else { return };
    let child = flow.runs.get(run_id);
    let exit = child
        .filter(|child| child.state != RunState::Succeeded)
        .and_then(result::exit_line)
        .filter(|exit| Some(exit.as_str()) != reason.as_deref());
    if let Some(exit) = exit {
        pieces.push(words(format!("{by}{exit}")));
    }
    let lines = outputs
        .get(run_id)
        .map(|chunks| output_lines(chunks))
        .unwrap_or_default();
    if lines.is_empty() {
        return;
    }
    let earlier = lines.len().saturating_sub(STEP_OUTPUT_LINES);
    let heading = if earlier > 0 {
        strings::RESULT_LAST_LINES
    } else {
        strings::RESULT_OUTPUT
    };
    pieces.push(words(format!("{by}{heading}:")));
    pieces.push(Piece::Lines(Cut {
        lines: lines[earlier..]
            .iter()
            .map(|line| format!("{by}{line}"))
            .collect(),
        earlier,
        keeps_last: true,
        indent: by.to_owned(),
    }));
}

/// The run's own output under how its process ended; none for a run that wrote nothing and
/// succeeded, one that never started and a flow's.
fn output(open: &ResultWindowModel) -> Vec<Piece> {
    let run = &open.run;
    let record = &run.run;
    if record.flow.is_some() || record.state == RunState::Rejected {
        return Vec::new();
    }
    let exit = result::exit_line(record);
    let heading = [Some(strings::RESULT_OUTPUT.to_owned()), exit.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(strings::SOURCE_SEPARATOR);
    let lines = output_lines(&run.chunks);
    if lines.is_empty() {
        let failed = result::ended(record.state) && record.state != RunState::Succeeded;
        return if failed && exit.is_some() {
            vec![words(heading), words(strings::RESULT_PRINTED_NOTHING)]
        } else {
            Vec::new()
        };
    }
    let (entries, _) = result::output_entries(&run.chunks, "");
    let repeats = run.shown.files.iter().find(|(_, text)| {
        text.as_deref()
            .is_some_and(|text| result::output_repeats(&entries, text))
    });
    if let Some((file, _)) = repeats {
        let same = strings::details_output_repeats(file.heading());
        return vec![words(heading), words(same)];
    }
    vec![
        words(heading),
        Piece::Lines(Cut {
            lines,
            earlier: 0,
            keeps_last: true,
            indent: String::new(),
        }),
    ]
}

/// Copy details' text for the open result; none when no result is open. `outputs` holds what the
/// failed steps wrote (`AppCore::read_failed_outputs`), and `zone` is the Mac's time zone.
pub(crate) fn text(model: &Model, outputs: &Outputs, zone: Option<&str>) -> Option<String> {
    let open = model.windows.result.as_ref()?;
    let run = &open.run;
    let record = &run.run;
    let report = run.result.as_ref().and_then(result::reported);
    let mut sections = vec![facts(model, open, zone)];

    let mut said: Vec<Piece> = Vec::new();
    said.extend(
        report
            .and_then(result::summary)
            .map(|said| words(log_lines(&said))),
    );
    said.extend(
        run.failed_step
            .as_ref()
            .map(|failed| words(log_lines(failed))),
    );
    sections.push(said);

    let outcome = run
        .result
        .as_ref()
        .and_then(|read| read.task_outcome.as_ref())
        .or(record.task_outcome.as_ref());
    if outcome.is_some_and(|outcome| result::report_differs(record.state, outcome)) {
        let pair = result::outcome_pair(run);
        let mut lines = vec![words(format!("{}: {}", pair.saw_label, pair.saw))];
        lines.extend(
            pair.reports
                .map(|reports| words(format!("{}: {}", reports.label, reports.outcome))),
        );
        sections.push(lines);
    }

    let checks: Vec<(String, bool)> = report
        .and_then(|report| report.get("checks"))
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .map(|check| {
            let name = check.get("name").and_then(Json::as_str).unwrap_or_default();
            let ok = check.get("ok").and_then(Json::as_bool).unwrap_or(false);
            (log_lines(name), ok)
        })
        .collect();
    if !checks.is_empty() {
        let passed = checks.iter().filter(|(_, ok)| *ok).count();
        let mut lines = vec![words(format!(
            "{}{}{}",
            strings::RESULT_CHECKS,
            strings::SOURCE_SEPARATOR,
            strings::result_checks_passed(passed, checks.len())
        ))];
        lines.extend(
            checks
                .iter()
                .map(|(name, ok)| words(strings::details_check(name, *ok))),
        );
        sections.push(lines);
    }

    if let Some(flow) = &run.flow {
        let steps = steps(model, record, flow, outputs);
        if !steps.is_empty() {
            let mut lines = vec![words(strings::RESULT_STEPS)];
            lines.extend(steps);
            sections.push(lines);
        }
    }

    for (file, text) in &run.shown.files {
        if let Some(text) = text {
            sections.push(vec![
                words(file.heading()),
                Piece::Lines(Cut {
                    lines: text.split('\n').map(str::to_owned).collect(),
                    earlier: 0,
                    keeps_last: false,
                    indent: String::new(),
                }),
            ]);
        }
    }
    let named: Vec<Piece> = run
        .shown
        .files
        .iter()
        .filter(|(_, text)| text.is_none())
        .map(|(file, _)| words(log_lines(&super::windows::home_relative(model, &file.open))))
        .collect();
    if !named.is_empty() {
        let mut lines = vec![words(strings::DETAILS_FILES)];
        lines.extend(named);
        sections.push(lines);
    }

    sections.push(output(open));

    let links = result::shown_links(model, run);
    if !links.is_empty() {
        let mut lines = vec![words(strings::DETAILS_LINKS)];
        lines.extend(
            links
                .iter()
                .map(|link| words(format!("{}: {}", log_lines(&link.label), link.url))),
        );
        sections.push(lines);
    }
    sections.retain(|section| !section.is_empty());
    Some(joined(&sections, MOST_BYTES))
}

/// The sections a blank line apart, their cuttable lines sharing, in order, what the words leave
/// of `most` bytes.
fn joined(sections: &[Vec<Piece>], most: usize) -> String {
    let fixed: usize = sections
        .iter()
        .flatten()
        .map(|piece| match piece {
            Piece::Words(text) => text.len() + 2,
            // Room for the note of what was left out.
            Piece::Lines(_) => 64,
        })
        .sum();
    let mut room = most.saturating_sub(fixed);
    sections
        .iter()
        .map(|section| {
            section
                .iter()
                .map(|piece| match piece {
                    Piece::Words(text) => text.clone(),
                    Piece::Lines(cut) => cut.fitted(&mut room),
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// The records and the output of the open flow's failed steps, which the window doesn't show
    /// and Copy details carries. What can't be read is left out: the press still copies what is
    /// known.
    pub(super) fn read_failed_outputs(&mut self) -> Outputs {
        let mut outputs = Outputs::new();
        let Some(flow) = self
            .model
            .windows
            .result
            .as_ref()
            .and_then(|open| open.run.flow.as_ref())
        else {
            return outputs;
        };
        let runs: Vec<String> = flow
            .shown_rows()
            .filter(|row| row.failed == Some(true))
            .flat_map(|row| {
                let inside = flow.failed_inside(row);
                if inside.is_empty() { vec![row] } else { inside }
                    .into_iter()
                    .take(FAILED_ITEMS)
            })
            .filter_map(|row| row.run_id.clone())
            .collect();
        for run_id in runs {
            if let Ok(status) = ops::run_status(&mut self.client, &run_id)
                && let Some(open) = self.model.windows.result.as_mut()
                && let Some(flow) = open.run.flow.as_mut()
            {
                flow.runs.insert(run_id.clone(), status.run);
            }
            if let Ok(chunks) = self.read_output(&run_id) {
                outputs.insert(run_id, chunks);
            }
        }
        outputs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(count: usize) -> Vec<String> {
        (1..=count).map(|line| format!("line {line}")).collect()
    }

    /// A file keeps its first lines and output its last, each saying how many are left out; the
    /// words stay whole however little room there is.
    #[test]
    fn only_lines_are_cut_and_the_text_says_how_many() {
        let sections = |keeps_last| {
            vec![
                vec![words("Title"), words("Finished")],
                vec![
                    words("Heading"),
                    Piece::Lines(Cut {
                        lines: lines(100),
                        earlier: 0,
                        keeps_last,
                        indent: String::new(),
                    }),
                ],
                vec![words("Links")],
            ]
        };
        let whole = joined(&sections(false), MOST_BYTES);
        assert!(whole.contains("line 1\n") && whole.contains("line 100\n\nLinks"));
        assert!(!whole.contains("left out"));

        let head = joined(&sections(false), 200);
        assert!(head.len() <= 200, "{}", head.len());
        assert!(head.starts_with("Title\nFinished\n\nHeading\nline 1\nline 2\n"));
        let kept = head
            .lines()
            .filter(|line| line.starts_with("line "))
            .count();
        let left = strings::details_lines_left_out(100 - kept, false);
        assert!(head.ends_with(&format!("{left}\n\nLinks")), "{head}");

        let tail = joined(&sections(true), 200);
        assert!(tail.contains("earlier lines left out]\nline "), "{tail}");
        assert!(tail.ends_with("line 100\n\nLinks"), "{tail}");

        let none = joined(&sections(false), 1);
        assert_eq!(
            none,
            "Title\nFinished\n\nHeading\n[100 lines left out]\n\nLinks"
        );
    }

    #[test]
    fn a_time_is_the_macs_own() {
        let at = "2026-12-25T11:54:03.000Z";
        let said = |zone| day_and_time(at, zone).unwrap();
        assert_eq!(said(Some("Europe/Belgrade")), "Dec 25, 2026 at 12:54");
        assert_eq!(said(Some("Asia/Tokyo")), "Dec 25, 2026 at 20:54");
        assert_eq!(said(None), "Dec 25, 2026 at 11:54 UTC");
        assert_eq!(said(Some("Not/AZone")), "Dec 25, 2026 at 11:54 UTC");
    }
}
