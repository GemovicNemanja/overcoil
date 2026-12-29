//! A run's facts as the result window, the menu and the decision window show them
//! (`spec/design/core-screens.md`, the result window): the outcome pair, what Overcoil saw beside
//! what the routine reports, never merged, the exit line, the output's entries and text, the
//! links a result reports, and whether Run again applies. The routine's own words are only ever
//! quoted under their source.

use overcoil_protocol::envelope::{Diagnostic, DiagnosticSeverity, Encoding};
use overcoil_protocol::ops::{
    ArtifactReadResult, BoundValue, CatalogueState, ClientKind, EnvSource, InputValue, Inputs,
    ProcessOutcome, RequestedBy, RequesterKind, ResultFileState, ResultGetResult, Run, RunPolicy,
    RunState, TaskOutcome, TaskStatus,
};
use overcoil_protocol::scheduling::SavedValue;
use serde_json::Value as Json;

use crate::document::{self, OutputItem};

use super::action::{Action, WindowAction};
use super::copied::{self, CopiedControl};
use super::labels::{self, CommandState};
use super::model::{Model, RunModel};
use super::state::{LinkButtonView, OutcomePairView, OutputEntry, TaskCardView, Tone};
use super::strings;

/// Flows have a composed report in place of a result file (`spec/results/flows.md`).
pub(crate) fn reported(read: &ResultGetResult) -> Option<&serde_json::Map<String, Json>> {
    read.result
        .as_ref()
        .or_else(|| read.flow_result.as_ref().and_then(Option::as_ref))
}

/// The routine's summary as its result reports it; none when it reported none, or one that is
/// empty or only white space, which a normalized result holds for a file that wrote no summary
/// (`spec/results/result-file.md`), so no surface shows an empty line or a dangling separator.
pub(crate) fn summary(result: &serde_json::Map<String, Json>) -> Option<String> {
    result
        .get("summary")
        .and_then(Json::as_str)
        .filter(|summary| !summary.trim().is_empty())
        .map(str::to_owned)
}

/// A result's deliverable as the file to open and the path to name it by.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Deliverable {
    /// The absolute path the runtime resolved the deliverable to.
    pub open: String,
    /// The path as a person reads it: an absolute one as it is, one in the artifact directory as
    /// its normalized path there.
    pub shown: String,
    /// Its name as `artifact.read` takes it, for one in the artifact directory.
    pub artifact: Option<String>,
    /// What the routine calls it, escaped onto one line; none when it gave no label.
    pub label: Option<String>,
}

impl Deliverable {
    /// What heads its text: what the routine calls it, or its name.
    pub fn heading(&self) -> &str {
        self.label
            .as_deref()
            .unwrap_or_else(|| self.shown.rsplit('/').next().unwrap_or(&self.shown))
    }
}

/// The most file text one result window shows, its files taken in the result's order, and so the
/// most any one read asks for (`spec/design/core-screens.md`, run result).
pub(crate) const FILE_TEXT_BYTES: u64 = 65_536;

/// The files a result's deliverables name, in its order, without those the runtime refused.
pub(crate) fn deliverables(
    support: &std::path::Path,
    run_id: &str,
    read: &ResultGetResult,
) -> Vec<Deliverable> {
    reported(read)
        .and_then(|report| report.get("deliverables"))
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, item)| {
            let mut file = deliverable(
                support,
                run_id,
                item.get("path").and_then(Json::as_str)?,
                deliverable_refused(&read.result_diagnostics, index),
            )?;
            file.label = item
                .get("label")
                .and_then(Json::as_str)
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .map(document::output::escaped_text);
            Some(file)
        })
        .collect()
}

/// Whether the run was given a value its output is redacted of, a saved secret or a sensitive
/// input (`spec/protocol/envelopes.md`), or its record doesn't say which variables it got. Files
/// aren't redacted (`spec/results/run-directories.md`), so such a value could stand in one.
pub(crate) fn redacts(run: &Run) -> bool {
    run.inputs
        .values()
        .any(|value| matches!(value, BoundValue::Masked(_)))
        || run.environment.as_ref().is_none_or(|variables| {
            variables
                .iter()
                .any(|variable| variable.source == EnvSource::Secret || variable.slot.is_some())
        })
}

/// A file's whole text with its line breaks, escaped as output is; none for a range that isn't
/// the whole file, bytes that aren't UTF-8, and a file with nothing but white space.
pub(crate) fn file_text(served: &ArtifactReadResult) -> Option<String> {
    let whole = served.eof && served.offset == 0 && served.length == served.size;
    if !whole || served.encoding != Encoding::Utf8 || served.data.trim().is_empty() {
        return None;
    }
    let text = served.data.strip_suffix('\n').unwrap_or(&served.data);
    Some(document::output::log_lines(text))
}

/// Whether the output says exactly what `text`, a file shown in full, says: every line on
/// standard output, nothing lost, line feeds at either's end aside.
pub(crate) fn output_repeats(entries: &[OutputEntry], text: &str) -> bool {
    let mut lines = Vec::new();
    for entry in entries {
        match entry {
            OutputEntry::Line {
                stderr: false,
                line,
                ..
            } => lines.push(line.plain_text()),
            OutputEntry::Line { .. } | OutputEntry::Gap { .. } => return false,
        }
    }
    lines.join("\n").trim_end_matches('\n') == text.trim_end_matches('\n')
}

/// The file a result's deliverable names, as `spec/results/result-file.md` resolves it: a path
/// that begins with `/` as it is, any other inside the run's artifact directory under `support`,
/// normalized lexically. None for a path the runtime refused with an error, one holding U+0000 or
/// ending in `/`, and a relative path whose `..` leaves the artifact directory: nothing is opened
/// for those.
pub(crate) fn deliverable(
    support: &std::path::Path,
    run_id: &str,
    path: &str,
    refused: bool,
) -> Option<Deliverable> {
    if refused || path.contains('\0') || path.ends_with('/') {
        return None;
    }
    if path.starts_with('/') {
        return Some(Deliverable {
            open: path.to_owned(),
            shown: path.to_owned(),
            artifact: None,
            label: None,
        });
    }
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            name => segments.push(name),
        }
    }
    if segments.is_empty() {
        return None;
    }
    let shown = segments.join("/");
    let file = crate::client::Paths::new(support).artifact(run_id, &shown);
    Some(Deliverable {
        open: file.to_str()?.to_owned(),
        artifact: Some(shown.clone()),
        shown,
        label: None,
    })
}

/// Whether the runtime refused deliverable `index` of a result with an error at its path.
pub(crate) fn deliverable_refused(diagnostics: &[Diagnostic], index: usize) -> bool {
    let field = format!("/deliverables/{index}/path");
    diagnostics.iter().any(|diagnostic| {
        diagnostic.severity == DiagnosticSeverity::Error
            && diagnostic.field.as_deref() == Some(field.as_str())
    })
}

/// Whether a run is one to fix, which makes asking the person's agent the run toolbar's primary
/// action: its process failed or timed out, or the routine reported its task incomplete or
/// failed. A run that finished with no report or an unreadable one, was cancelled, interrupted or
/// never started is not, since nothing says the routine itself went wrong.
pub(crate) fn needs_fixing(state: RunState, outcome: Option<&TaskOutcome>) -> bool {
    matches!(state, RunState::Failed | RunState::TimedOut)
        || outcome.is_some_and(|outcome| {
            outcome.result_file == ResultFileState::Valid
                && matches!(
                    outcome.status,
                    Some(TaskStatus::Incomplete | TaskStatus::Failed)
                )
        })
}

/// How long something that began at `started` has run by `now`, in whole seconds; none for an
/// instant that can't be read, and none before it began.
pub(crate) fn elapsed_seconds(started: &str, now: i64) -> Option<u64> {
    overcoil_protocol::time::parse_time(started)
        .and_then(|started| u64::try_from(now - started).ok())
        .map(|ms| ms / 1000)
}

/// Whether a run has ended: nothing about it changes any more.
pub(crate) fn ended(state: RunState) -> bool {
    matches!(
        state,
        RunState::Succeeded
            | RunState::Failed
            | RunState::Cancelled
            | RunState::TimedOut
            | RunState::InterruptedUnknown
            | RunState::Rejected
    )
}

/// The rejection code a person's decline leaves on a run.
pub(crate) const DECLINED: &str = "confirmation_declined";

/// Whether the app principal asked for the run, which the run record names as `app`.
pub(crate) fn is_app(requested_by: &RequestedBy) -> bool {
    requested_by.principal_kind == Some(ClientKind::App)
}

/// The requester by the name it goes by (`labels::client_label`), or its short ID when no
/// enrollment names it.
pub(crate) fn principal_name(requested_by: &RequestedBy) -> String {
    requested_by.principal_name.as_deref().map_or_else(
        || {
            requested_by
                .principal_id
                .as_deref()
                .map(strings::short_id)
                .unwrap_or_default()
        },
        labels::client_label,
    )
}

/// What Overcoil saw beside what the routine reports, never merged into one verdict. A run its
/// person declined says so; a run whose process never started has no routine half.
pub(crate) fn outcome_pair(run: &RunModel) -> OutcomePairView {
    let record = &run.run;
    let declined = record.state == RunState::Rejected
        && record
            .rejection
            .as_ref()
            .is_some_and(|rejection| rejection.code == "confirmation_declined");
    let outcome = run
        .result
        .as_ref()
        .and_then(|result| result.task_outcome.as_ref())
        .or(record.task_outcome.as_ref());
    let status = outcome.and_then(|outcome| outcome.status);
    let started = record.state != RunState::Rejected
        && (record.started_at.is_some() || record.process_outcome.is_some());
    OutcomePairView {
        saw_label: strings::SAW_LABEL.to_owned(),
        saw: labels::run_words(record, declined.then_some(DECLINED))
            .1
            .to_owned(),
        reports: started.then(|| TaskCardView {
            label: strings::REPORTS_LABEL.to_owned(),
            outcome: outcome
                .map_or(strings::TASK_CARD_NO_REPORT, |outcome| {
                    labels::task_outcome_words(outcome).0
                })
                .to_owned(),
            tone: task_tone(status),
        }),
    }
}

/// Whether what the routine reports says something the run's state doesn't: a report Overcoil
/// couldn't read, or a task outcome other than the one the state already says, done for a run
/// that succeeded and failed for one that failed. With no report, or one that agrees, the outcome
/// chip and the routine's summary say it all; the two facts stay apart either way.
pub(crate) fn report_differs(state: RunState, outcome: &TaskOutcome) -> bool {
    match (outcome.result_file, outcome.status) {
        (ResultFileState::Invalid, _) => true,
        (ResultFileState::Missing, _) | (_, None) => false,
        (_, Some(TaskStatus::Complete)) => state != RunState::Succeeded,
        (_, Some(TaskStatus::Failed)) => state != RunState::Failed,
        (_, Some(TaskStatus::Incomplete)) => true,
    }
}

/// The tone of what the routine reports: done in the success tone, incomplete in the caution
/// tone, failed in the failure tone, and no status neutral.
pub(crate) fn task_tone(status: Option<TaskStatus>) -> Tone {
    match status {
        Some(TaskStatus::Complete) => Tone::Success,
        Some(TaskStatus::Incomplete) => Tone::Caution,
        Some(TaskStatus::Failed) => Tone::Failure,
        None => Tone::Neutral,
    }
}

/// What the record says of how the process ended: its exit code against the codes the command
/// accepts, its signal, or why it didn't start.
pub(crate) fn exit_line(run: &Run) -> Option<String> {
    process_line(
        run.process_outcome.as_ref()?,
        run.state,
        run.accepted_exit_codes.as_deref(),
    )
}

/// A retained step result can still hold the exit code after the run record became unavailable.
pub(crate) fn process_line(
    outcome: &ProcessOutcome,
    state: RunState,
    accepted: Option<&[u8]>,
) -> Option<String> {
    match (outcome.exit_code, &outcome.signal, &outcome.spawn_error) {
        (Some(code), _, _) => Some(strings::exit_code_text(
            code,
            state == RunState::Succeeded,
            accepted,
        )),
        (None, Some(signal), _) => Some(strings::signal_text(signal)),
        (None, None, Some(error)) => Some(strings::spawn_text(error)),
        (None, None, None) => None,
    }
}

/// A link button for each link a normalized result holds, in its order, the label as inert text
/// over the host read from the address. A link whose address doesn't
/// have the form a link's URL must have is not shown: the runtime removed every one it refused,
/// so only a result that didn't come from it could hold one.
///
/// Copy link on a button pressed a moment ago, on the result of `run_id`, says "Copied".
pub(crate) fn link_buttons(
    model: &Model,
    run_id: &str,
    result: &serde_json::Map<String, Json>,
) -> Vec<LinkButtonView> {
    result
        .get("links")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(|link| {
            let label = link.get("label").and_then(Json::as_str)?;
            let url = link.get("url").and_then(Json::as_str)?;
            let host = overcoil_format::link_host(url)?;
            let control = CopiedControl::ResultLink {
                run_id: run_id.to_owned(),
                url: url.to_owned(),
            };
            Some(LinkButtonView {
                label: label.to_owned(),
                host: host.to_owned(),
                url: url.to_owned(),
                accessibility_label: strings::link_accessibility(label, host),
                open_label: strings::RESULT_OPEN.to_owned(),
                open: Action::OpenLink {
                    url: url.to_owned(),
                },
                copy_label: copied::label(model, &control, strings::COPY_LINK),
                copy: Action::from(WindowAction::CopyResultLink {
                    url: url.to_owned(),
                }),
                copied: copied::shows(model, &control),
            })
        })
        .collect()
}

/// The links a result shows: the ones its run reports, then for a flow the ones of the steps whose
/// files it shows. The flow's own links are its result step's, which may be one of those, so a
/// link already there shows once.
pub(crate) fn shown_links(model: &Model, run: &RunModel) -> Vec<LinkButtonView> {
    let run_id = &run.run.run_id;
    let mut links = run
        .result
        .as_ref()
        .and_then(reported)
        .map(|report| link_buttons(model, run_id, report))
        .unwrap_or_default();
    for step in &run.shown.reports {
        for link in link_buttons(model, run_id, step) {
            if !links
                .iter()
                .any(|held| held.url == link.url && held.label == link.label)
            {
                links.push(link);
            }
        }
    }
    links
}

/// Both streams as numbered entries, each line marked when it holds `query`, case aside; and how
/// many lines there are. An empty query matches nothing.
pub(crate) fn output_entries(
    chunks: &[overcoil_protocol::envelope::Chunk],
    query: &str,
) -> (Vec<OutputEntry>, u64) {
    let (items, _) = document::render_interleaved(chunks);
    let needle = document::output::log_text(query).to_lowercase();
    let mut number = 0;
    let entries = items
        .into_iter()
        .map(|item| match item {
            OutputItem::Line { stderr, line } => {
                number += 1;
                let matched =
                    !needle.is_empty() && line.plain_text().to_lowercase().contains(&needle);
                OutputEntry::Line {
                    number,
                    stderr,
                    line,
                    matched,
                }
            }
            OutputItem::Gap { bytes, .. } => OutputEntry::Gap {
                text: strings::gap_text(bytes),
            },
        })
        .collect();
    (entries, number)
}

/// How a run is asked for again.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RunAgainPlan {
    /// `run.request` at once, as the app, with these inputs.
    Request { command: String, inputs: Inputs },
    /// `run.request` with the run's own inputs, as its record holds them.
    OwnInputs { command: String },
}

/// How Run again asks for a run like `run`: a scheduled run of a command that runs on its own is
/// asked for with its schedule's saved inputs, which the approval's scope then judges; any other
/// run with its own inputs. None for a verification's run and for a command the command list
/// shows neither approved nor running without approval, valid and turned on: the person's own
/// request runs such a command as the Commands window's Run does.
pub(crate) fn run_again_plan(model: &Model, run: &Run) -> Option<RunAgainPlan> {
    if run.requested_by.kind == RequesterKind::Verification {
        return None;
    }
    let entry = model
        .commands
        .iter()
        .find(|entry| entry.core.id.as_deref() == Some(run.command.id.as_str()))?;
    let core = &entry.core;
    let without_approval = super::windows::without_approval(core)
        && core.catalogue_state == CatalogueState::Valid
        && !core.disabled;
    if labels::state_of(core) != CommandState::Approved && !without_approval {
        return None;
    }
    let command = run.command.id.clone();
    let saved = run
        .requested_by
        .schedule_id
        .as_ref()
        .and_then(|schedule| model.schedule_details.get(schedule));
    if let Some(detail) = saved
        && entry.core.effective_policy == Some(RunPolicy::AllowScoped)
    {
        let inputs = detail
            .schedule
            .inputs
            .iter()
            .map(|(name, value)| {
                (
                    name.clone(),
                    match value {
                        SavedValue::Text(text) => InputValue::Text(text.clone()),
                        SavedValue::Integer(number) => InputValue::Integer(*number),
                        SavedValue::Boolean(flag) => InputValue::Boolean(*flag),
                        SavedValue::Json(value) => InputValue::Json(value.clone()),
                    },
                )
            })
            .collect();
        return Some(RunAgainPlan::Request { command, inputs });
    }
    Some(RunAgainPlan::OwnInputs { command })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deliverable resolves as `result-file.md` says: an absolute path as it is, a relative one
    /// normalized inside the run's artifact directory, and nothing for a path the runtime
    /// refused, one with U+0000 or a final `/`, or one whose `..` leaves the directory.
    #[test]
    fn a_deliverable_resolves_inside_its_runs_artifact_directory() {
        let support = std::path::Path::new("/s");
        let resolve = |path: &str| deliverable(support, "run_x", path, false);
        assert_eq!(
            resolve("a/./b//c.md"),
            Some(Deliverable {
                open: "/s/runs/run_x/artifacts/a/b/c.md".to_owned(),
                shown: "a/b/c.md".to_owned(),
                artifact: Some("a/b/c.md".to_owned()),
                label: None
            })
        );
        assert_eq!(
            resolve("a/../c.md").map(|file| file.open),
            Some("/s/runs/run_x/artifacts/c.md".to_owned())
        );
        assert_eq!(
            resolve("/Users/someone/out.md"),
            Some(Deliverable {
                open: "/Users/someone/out.md".to_owned(),
                shown: "/Users/someone/out.md".to_owned(),
                artifact: None,
                label: None
            })
        );
        for unusable in ["../c.md", "a/../../c.md", ".", "a/", "a\0b", ""] {
            assert_eq!(resolve(unusable), None, "{unusable:?}");
        }
        assert_eq!(deliverable(support, "run_x", "c.md", true), None);
    }

    /// A summary with words is the routine's, as it wrote it; an absent, empty, white-space or
    /// non-string one is none, so a flow's step row says its duration or "Done" instead.
    #[test]
    fn only_a_summary_with_words_is_one() {
        let summary_of = |value: Json| {
            let mut result = serde_json::Map::new();
            result.insert("summary".to_owned(), value);
            summary(&result)
        };
        assert_eq!(
            summary_of(Json::from(" Saved 12. ")).as_deref(),
            Some(" Saved 12. ")
        );
        assert_eq!(summary_of(Json::from("")), None);
        assert_eq!(summary_of(Json::from(" \n\t")), None);
        assert_eq!(summary_of(Json::Null), None);
        assert_eq!(summary(&serde_json::Map::new()), None);
    }

    #[test]
    fn every_report_has_a_tone_and_no_report_is_neutral() {
        let report = |result_file, status| {
            labels::task_outcome_words(&TaskOutcome {
                outputs_accepted: None,
                status,
                result_file,
            })
            .2
        };
        assert_eq!(
            report(ResultFileState::Valid, Some(TaskStatus::Complete)),
            Tone::Success
        );
        assert_eq!(
            report(ResultFileState::Valid, Some(TaskStatus::Incomplete)),
            Tone::Caution
        );
        assert_eq!(
            report(ResultFileState::Valid, Some(TaskStatus::Failed)),
            Tone::Failure
        );
        assert_eq!(report(ResultFileState::Valid, None), Tone::Neutral);
        // A file the routine didn't write, or that couldn't be read, reports nothing, whatever
        // status the record carries.
        for status in [None, Some(TaskStatus::Complete)] {
            assert_eq!(report(ResultFileState::Missing, status), Tone::Neutral);
            assert_eq!(report(ResultFileState::Invalid, status), Tone::Neutral);
        }
    }
}
