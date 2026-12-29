//! A flow's run as the step rows `run.steps` reports, with the flow's graph (`command.graph`) for
//! each step's number, child and member of the flow block, and the runs a row names read with
//! `run.status`: what the menu, a waiting step's page and a flow's result read of a running flow.

use std::borrow::Cow;
use std::collections::BTreeMap;

use overcoil_protocol::envelope::Encoding;
use overcoil_protocol::ops::{
    ArtifactEntry, CommandGraphResult, GraphStep, PendingPerson, ResultGetResult, Run,
    RunOutputParams, RunState, StepKind, StepLane, StepRow, StepSettled, TaskStatus, WaitingOn,
};
use serde_json::{Map, Value as Json};

use crate::client::{ClientError, ProtocolClient, ops};

use super::channel::ApprovalChannel;
use super::error::ActionError;
use super::model::{Model, ShownFiles};
use super::state::{ResultStepView, StepLineMark};
use super::{Action, AppCore, WindowAction, result, strings};

/// What the core read of a flow's run beside its record.
#[derive(Debug)]
pub(crate) struct FlowRunModel {
    pub graph: Graph,
    /// The flow's block as the run runs it, which only a result reads (`read_outline`).
    pub outline: Option<Outline>,
    /// The last line each running step's run wrote, by run ID, which only a result reads
    /// (`read_latest_lines`).
    pub latest: BTreeMap<String, LatestLine>,
    /// The run's step rows; empty when the runtime didn't give them.
    pub steps: Vec<StepRow>,
    /// The runs the rows name, by run ID, as `run.status` gave them.
    pub runs: BTreeMap<String, Run>,
    /// When the core last read the rows, by its clock: the timeline's "now".
    pub read_at: i64,
    /// A sub-flow's parent's graph, read while the parent's stop names a command.
    pub parent_graph: Option<Box<CommandGraphResult>>,
    /// The open offers its steps made, as `offer.list` lists them for this run; empty when the
    /// runtime doesn't serve it.
    pub offers: Vec<PendingPerson>,
    /// `result.get` of each step run that ran, by run ID, which the outline's lines read: its
    /// process outcome, summary and accepted outputs. Read once each, since an ended run's
    /// result doesn't change.
    pub results: BTreeMap<String, ResultGetResult>,
    /// `artifact.list` of each step run whose result names deliverables, by run ID, read once
    /// the flow's run ended, for the file its summary opens.
    pub kept: BTreeMap<String, Vec<ArtifactEntry>>,
}

impl FlowRunModel {
    /// Prefer the concrete failure to a fan-out or scope recording the same failure. A
    /// fan-out refused before expanding has its own cause, so it keeps its place in order.
    fn failed_row(&self) -> Option<&StepRow> {
        let mut failed = self.steps.iter().filter(|row| row.failed == Some(true));
        failed
            .clone()
            .find(|row| {
                row.settled == Some(StepSettled::Refused)
                    || (!row.fans_out && row.kind != StepKind::Scope)
            })
            .or_else(|| failed.next())
    }

    /// The names of the steps whose files a result shows: the ones the flow keeps, or the ones
    /// `result` names when it keeps none, in the version that ran. A flow whose file can't be
    /// read names the result step its flow result recorded.
    fn shown_steps<'a>(&'a self, read: Option<&'a ResultGetResult>) -> Vec<&'a str> {
        let named = |member: &str| -> Vec<&'a str> {
            match self
                .outline
                .as_ref()
                .and_then(|outline| outline.block.get(member))
            {
                Some(Json::String(step)) => vec![step.as_str()],
                Some(Json::Array(steps)) => steps.iter().filter_map(Json::as_str).collect(),
                _ => Vec::new(),
            }
        };
        let mut steps = named("keep");
        if steps.is_empty() {
            steps = named("result");
        }
        if steps.is_empty() {
            steps.extend(
                read.and_then(result::reported)
                    .and_then(|report| report.get("result_step"))
                    .and_then(Json::as_str),
            );
        }
        steps
    }

    /// Whether the runtime still holds the artifact `name` of the step run `run_id`.
    fn holds(&self, run_id: &str, name: &str) -> bool {
        self.kept
            .get(run_id)
            .into_iter()
            .flatten()
            .any(|artifact| artifact.name == name && artifact.removed_at.is_none())
    }

    /// The rows a result shows, in the order of the version that ran: the flow's top-level steps,
    /// with a scope's services and inner steps in its place unless the scope runs once for each
    /// item. A fan-out, a scope's included, stands for its items.
    pub(super) fn shown_rows(&self) -> impl Iterator<Item = &StepRow> {
        self.steps.iter().filter(|row| {
            row.items.is_empty()
                && match self.scope_of(&row.step) {
                    Some(scope) => !self.fans_out(scope),
                    None => !self.stands_apart(row),
                }
        })
    }

    /// Whether a scope's row gives its place to the steps inside it: it doesn't fan out, and the
    /// runtime listed what is inside.
    fn stands_apart(&self, row: &StepRow) -> bool {
        row.kind == StepKind::Scope
            && !self.fans_out(&row.step)
            && self
                .steps
                .iter()
                .any(|inner| self.scope_of(&inner.step) == Some(row.step.as_str()))
    }

    fn entry(&self, step: &str) -> Option<&OutlineStep> {
        self.outline.as_ref()?.steps.get(step)
    }

    fn fans_out(&self, step: &str) -> bool {
        self.entry(step).is_some_and(|entry| entry.fans_out)
            || self
                .steps
                .iter()
                .any(|row| row.step == step && (row.fans_out || !row.items.is_empty()))
    }

    /// The row that says how `row` settled: its own, or its scope's for one the scope settled
    /// without beginning.
    fn settling<'a>(&'a self, row: &'a StepRow) -> &'a StepRow {
        if row.lane == StepLane::Settled {
            return row;
        }
        self.scope_of(&row.step)
            .and_then(|scope| {
                self.steps.iter().find(|outer| {
                    outer.step == scope && outer.items.is_empty() && outer.lane == StepLane::Settled
                })
            })
            .filter(|_| row.lane == StepLane::Pending)
            .unwrap_or(row)
    }

    /// Which of the shown rows a running flow is at, from 1, and how many there are: the first
    /// whose work is under way, or where none's is the one after those that settled. None while
    /// the runtime gave no rows.
    pub(super) fn place(&self, run: &Run, now: i64) -> Option<(usize, usize)> {
        let rows: Vec<&StepRow> = self.shown_rows().collect();
        let works = rows.iter().position(|row| {
            let stands = self.stands(run, row, now);
            stands.so_far.is_some() || stands.phase == strings::STOPPING
        });
        let settled = self.settled_rows();
        let at = works.unwrap_or(settled) + 1;
        (!rows.is_empty()).then(|| (at.min(rows.len()), rows.len()))
    }

    fn settled_rows(&self) -> usize {
        self.shown_rows()
            .filter(|row| self.settling(row).lane == StepLane::Settled)
            .count()
    }

    fn scope_of(&self, step: &str) -> Option<&str> {
        self.outline.as_ref()?.steps.get(step)?.scope.as_deref()
    }

    /// The rows a fan-out's or a scope's own row stands for.
    pub(super) fn inside<'a>(&'a self, row: &'a StepRow) -> impl Iterator<Item = &'a StepRow> {
        self.steps.iter().filter(move |inner| {
            (inner.step == row.step && !inner.items.is_empty())
                || self.scope_of(&inner.step) == Some(row.step.as_str())
        })
    }

    /// The failed rows a failed fan-out's or scope's own row stands for: the ones with a cause of
    /// their own.
    pub(super) fn failed_inside<'a>(&'a self, row: &'a StepRow) -> Vec<&'a StepRow> {
        self.inside(row)
            .filter(|inner| inner.failed == Some(true) && !inner.fans_out)
            .collect()
    }

    /// A step's title: its command's in the command list, else the one the graph read, else the
    /// name the flow's file gives its command, else the step's own.
    pub(super) fn step_title(&self, model: &Model, step: &str) -> String {
        let graph = match &self.graph {
            Graph::Read(graph) => Some(graph.as_ref()),
            Graph::Unserved | Graph::Unread => None,
        };
        // A scope that fans out has no command of its own, so it takes the first one inside it.
        let entry = self.entry(step).map(|entry| {
            let inside = self
                .outline
                .iter()
                .flat_map(|outline| outline.steps.values());
            inside
                .filter(|inner| entry.child.is_none() && inner.scope.as_deref() == Some(step))
                .min_by_key(|inner| inner.order)
                .unwrap_or(entry)
        });
        let child = entry.and_then(|entry| entry.child.as_deref());
        child
            .and_then(|id| {
                if model.command(id).is_some() {
                    return Some(model.title_for(id, id));
                }
                let child = graph?
                    .children
                    .iter()
                    .find(|child| child.command_id == id)?;
                child.title.clone().or_else(|| child.name.clone())
            })
            .or_else(|| entry.and_then(|entry| entry.name.clone()))
            .unwrap_or_else(|| step.to_owned())
    }

    /// The flow's top-level steps, how each stands at `model.now` and what its routine reported.
    /// A step whose run exists opens it, also while it runs.
    pub(super) fn step_views(&self, model: &Model, run: &Run) -> Vec<ResultStepView> {
        self.shown_rows()
            .map(|row| {
                let read = row.run_id.as_ref().and_then(|id| self.results.get(id));
                let now = self.stands(run, row, model.now);
                let open = match row.lane {
                    StepLane::Settled => read.map(|read| read.run_id.clone()),
                    // A poll between two checks has nothing under way to open.
                    _ => row.run_id.clone().filter(|_| !self.between_checks(row)),
                };
                let latest = self.latest_line(model, run, row);
                ResultStepView {
                    step: row.step.clone(),
                    title: self.step_title(model, &row.step),
                    state: now.state(),
                    phase: now.phase.into_owned(),
                    mark: now.mark,
                    summary: read.and_then(result::reported).and_then(result::summary),
                    latest: latest.as_ref().map(|(line, _)| line.clone()),
                    latest_age: latest
                        .and_then(|(_, age)| age)
                        .map(|age| format!("{}{age}", strings::SOURCE_SEPARATOR)),
                    open: open.map(|run_id| Action::from(WindowAction::OpenStepResult { run_id })),
                }
            })
            .collect()
    }

    /// "1 of 4 done" while the flow is under way, every settled step counted; none once it ended.
    pub(super) fn progress(&self, run: &Run) -> Option<String> {
        let of = self.shown_rows().count();
        (of > 0 && !result::ended(run.state))
            .then(|| strings::result_steps_done(self.settled_rows(), of))
    }

    /// When each running time the steps show began.
    pub(super) fn counting_since(&self, run: &Run, now: i64) -> Vec<i64> {
        self.shown_rows()
            .filter_map(|row| match self.stands(run, row, now).so_far {
                Some(SoFar::Since { began, .. }) => Some(began),
                _ => None,
            })
            .collect()
    }

    /// When each age beside a running step's latest line next reads differently.
    pub(super) fn ages_change(&self, model: &Model, run: &Run) -> Vec<i64> {
        self.shown_rows()
            .filter_map(|row| {
                self.latest_line(model, run, row)?;
                let since = model.windows.output_seen.get(row.run_id.as_ref()?)?.since?;
                let whole = (model.now - since).max(0) / MINUTE_MS;
                Some(since + (whole + 1) * MINUTE_MS)
            })
            .collect()
    }

    /// The last line a running step wrote, and "3 min ago" once it is a minute old and the core
    /// knows when it came. None for a step that isn't running or wrote nothing.
    pub(super) fn latest_line(
        &self,
        model: &Model,
        run: &Run,
        row: &StepRow,
    ) -> Option<(String, Option<String>)> {
        let run_id = row.run_id.as_ref()?;
        let latest = self.latest.get(run_id)?;
        if self.stands(run, row, model.now).mark != StepLineMark::Running {
            return None;
        }
        let age = model
            .windows
            .output_seen
            .get(run_id)
            .and_then(|seen| seen.since)
            .map(|since| (model.now - since) / MINUTE_MS)
            .and_then(|minutes| u64::try_from(minutes).ok())
            .filter(|minutes| *minutes > 0)
            .map(strings::minutes_ago);
        Some((latest.line.clone(), age))
    }

    /// Whether a poll waits between two checks, or checks again after one, that went well: its
    /// work is elsewhere. One whose last check failed tries again as a retry does.
    fn between_checks(&self, row: &StepRow) -> bool {
        self.entry(&row.step)
            .is_some_and(|entry| entry.every.is_some())
            && matches!(row.lane, StepLane::Parked | StepLane::Active)
            && row
                .attempts
                .iter()
                .rfind(|attempt| attempt.ended_at.is_some())
                .is_some_and(|attempt| attempt.state == RunState::Succeeded)
    }

    /// How a step stands: as it settled, or while the flow is under way what it does or waits
    /// for.
    pub(super) fn stands(&self, run: &Run, row: &StepRow, now: i64) -> Stands {
        let settling = self.settling(row);
        if settling.lane == StepLane::Settled || result::ended(run.state) {
            let (phase, mark) = settled_words(settling);
            return Stands::of(phase, mark);
        }
        let under_way = |phase: &'static str| Stands::of(phase, StepLineMark::Running);
        let entry = self.entry(&row.step);
        let own = row.run_id.as_ref().and_then(|id| self.runs.get(id));
        let stopping = match own {
            Some(child) => super::cleanup::stopping(child),
            None => super::cleanup::stopping(run) && !entry.is_some_and(|entry| entry.always),
        };
        let composite = row.kind == StepKind::Scope || row.fans_out;
        // A scope's own row stays pending while what is inside it runs, so only that says how it
        // stands.
        if composite && (row.lane != StepLane::Pending || self.has_begun(row)) {
            if stopping {
                return under_way(strings::STOPPING);
            }
            return match self.all_wait(row) {
                Some(waits) => waits,
                None => self.runs_items(row, now),
            };
        }
        if row.lane == StepLane::Active && stopping {
            return under_way(strings::STOPPING);
        }
        if self.between_checks(row)
            && let Some(every) = entry.and_then(|entry| entry.every)
        {
            return Stands::of(strings::checks_every(every), StepLineMark::Ahead);
        }
        if let Some(words) = row
            .waiting
            .as_ref()
            .and_then(|waiting| waiting_words(waiting.on))
        {
            return under_way(words);
        }
        if row.lane == StepLane::Pending {
            if !row.attempts.is_empty() {
                return under_way(strings::RESULT_STEP_TRYING_AGAIN);
            }
            let follows = row
                .waiting
                .as_ref()
                .is_none_or(|waiting| waiting.on == WaitingOn::Steps);
            // An inner step waits for its scope's services as a step waits for the one before it.
            let service_first = row
                .waiting
                .as_ref()
                .is_some_and(|waiting| waiting.on == WaitingOn::Readiness);
            if (follows || service_first) && row.began_at.is_none() {
                return Stands::of(strings::RESULT_STEP_NOT_STARTED, StepLineMark::Ahead);
            }
            return under_way(strings::OUTCOME_WAITING_TO_START);
        }
        if matches!(
            row.run_state,
            Some(RunState::Requested | RunState::Queued | RunState::AwaitingConfirmation)
        ) {
            return under_way(strings::OUTCOME_WAITING_TO_START);
        }
        let began = own
            .and_then(|child| child.started_at.as_deref())
            .or_else(|| row.attempts.last()?.started_at.as_deref())
            .or(row.began_at.as_deref());
        running_since(began, now)
    }

    /// Whether anything of a scope or a fan-out began.
    fn has_begun(&self, row: &StepRow) -> bool {
        row.began_at.is_some()
            || self.inside(row).any(|inner| {
                inner.began_at.is_some()
                    || matches!(
                        inner.lane,
                        StepLane::Parked | StepLane::Active | StepLane::Settled
                    )
            })
    }

    /// What a scope or a fan-out waits for once everything under way inside it waits; none while
    /// anything there runs or checks, and where nothing there says what it waits for.
    fn all_wait(&self, row: &StepRow) -> Option<Stands> {
        let words: Option<Vec<&'static str>> = self
            .inside(row)
            .filter(|inner| matches!(inner.lane, StepLane::Parked | StepLane::Active))
            .map(|inner| {
                inner
                    .waiting
                    .as_ref()
                    .filter(|_| !self.between_checks(inner))
                    .and_then(|waiting| waiting_words(waiting.on))
            })
            .collect();
        words?
            .first()
            .map(|words| Stands::of(*words, StepLineMark::Running))
    }

    /// "Running \u{b7} 3 of 8" by a scope's or a fan-out's items, or its time where it has none yet.
    fn runs_items(&self, row: &StepRow, now: i64) -> Stands {
        let (mut done, mut of) = (0, 0);
        for item in self.inside(row).filter(|inner| inner.step == row.step) {
            of += 1;
            done += usize::from(item.lane == StepLane::Settled);
        }
        if of == 0 {
            return running_since(row.began_at.as_deref(), now);
        }
        Stands {
            so_far: Some(SoFar::Items { done, of }),
            ..Stands::of(strings::OUTCOME_RUNNING, StepLineMark::Running)
        }
    }

    /// Whether a step that failed had started, and why it failed: the first of what refused it,
    /// how its run was stopped, what its routine reported and how its process ended.
    pub(super) fn failure(&self, row: &StepRow) -> (bool, Option<String>) {
        let child = row.run_id.as_ref().and_then(|id| self.runs.get(id));
        let read = row.run_id.as_ref().and_then(|id| self.results.get(id));
        let state = child
            .map(|run| run.state)
            .or(row.run_state)
            .or_else(|| read.map(|r| r.state));
        let process = child
            .and_then(|run| run.process_outcome.as_ref())
            .or_else(|| read.and_then(|r| r.process_outcome.as_ref()));
        let task = read
            .and_then(|r| r.task_outcome.as_ref())
            .or_else(|| child.and_then(|run| run.task_outcome.as_ref()));
        let refused = row.settled == Some(StepSettled::Refused);
        let spawn_error = process.and_then(|outcome| outcome.spawn_error.as_deref());
        let started = !refused && state != Some(RunState::Rejected) && spawn_error.is_none();
        let reason = if refused {
            row.reason
                .as_deref()
                .and_then(strings::step_refused_reason)
                .map(str::to_owned)
        } else if state == Some(RunState::Rejected) {
            child
                .and_then(|run| run.rejection.as_ref())
                .map(|error| error.message.clone())
        } else if let Some(error) = spawn_error {
            Some(error.to_owned())
        } else {
            let summary = read.and_then(result::reported).and_then(result::summary);
            match state {
                Some(RunState::TimedOut) => Some(strings::STEP_TIMEOUT.to_owned()),
                Some(RunState::Cancelled) => Some(strings::STEP_CANCELLED.to_owned()),
                Some(RunState::InterruptedUnknown) => Some(strings::STEP_INTERRUPTED.to_owned()),
                _ if task.is_some_and(|outcome| outcome.outputs_accepted == Some(false)) => {
                    Some(strings::STEP_OUTPUTS_MISSING.to_owned())
                }
                _ if summary.is_some() => summary,
                Some(RunState::Succeeded)
                    if task.and_then(|t| t.status).or(row.task_status)
                        == Some(TaskStatus::Failed) =>
                {
                    Some(strings::STEP_TASK_FAILED.to_owned())
                }
                Some(RunState::Failed) => process.and_then(|outcome| {
                    result::process_line(
                        outcome,
                        RunState::Failed,
                        child.and_then(|run| run.accepted_exit_codes.as_deref()),
                    )
                }),
                _ => None,
            }
        };
        (started, reason)
    }

    /// The first failed step by its command's title, as its row names it, and why it failed.
    pub(super) fn failed_step(&self, model: &Model) -> Option<String> {
        let row = self.failed_row()?;
        let (started, reason) = self.failure(row);
        // Item labels can be derived from inputs. Copy only the ordinal to the clipboard.
        let item = row
            .items
            .last()
            .map(|index| strings::item_label(None, *index));
        let title = self.step_title(model, &row.step);
        Some(strings::result_step_failed(
            &title,
            self.told_apart_by(model, row, &title),
            item.as_deref(),
            started,
            reason.as_deref(),
        ))
    }

    /// The number of the shown row `row` is or is inside, from 1, when another shown row has its
    /// title too.
    fn told_apart_by(&self, model: &Model, row: &StepRow, title: &str) -> Option<usize> {
        let scope = self.scope_of(&row.step);
        let own = |shown: &StepRow| shown.step == row.step || Some(shown.step.as_str()) == scope;
        let twin = self
            .shown_rows()
            .any(|shown| !own(shown) && self.step_title(model, &shown.step) == title);
        let at = self.shown_rows().position(own)?;
        twin.then_some(at + 1)
    }
}

/// How a step of an ended flow settled, in words, and its mark: done, failed, or stopped for one
/// that didn't run.
fn settled_words(row: &StepRow) -> (&'static str, StepLineMark) {
    if row.run_state == Some(RunState::Cancelled) {
        return (strings::STEP_STOPPED, StepLineMark::Stopped);
    }
    if row.failed == Some(true) {
        return (strings::STEP_FAILED, StepLineMark::Failed);
    }
    match row.settled {
        Some(StepSettled::Ran) => (strings::RESULT_STEP_FINISHED, StepLineMark::Done),
        Some(StepSettled::HandedOff) => (strings::RESULT_STEP_HANDED_OFF, StepLineMark::Done),
        Some(StepSettled::Offered) => (strings::RESULT_STEP_OFFERED, StepLineMark::Stopped),
        Some(StepSettled::Skipped) => (
            strings::result_step_skipped(row.reason.as_deref()),
            StepLineMark::Stopped,
        ),
        Some(StepSettled::Refused) => (strings::STEP_FAILED, StepLineMark::Failed),
        None => (strings::RESULT_STEP_DIDNT_RUN, StepLineMark::Stopped),
    }
}

/// The words for what a step under way waits for; none for what a step that hasn't begun waits
/// for, which its lane says.
fn waiting_words(on: WaitingOn) -> Option<&'static str> {
    match on {
        WaitingOn::Person | WaitingOn::Confirmation => Some(strings::OUTCOME_WAITING_FOR_YOU),
        WaitingOn::NextAttempt => Some(strings::RESULT_STEP_TRYING_AGAIN),
        WaitingOn::RunAhead | WaitingOn::RunningLimit => Some(strings::OUTCOME_WAITING_TO_START),
        WaitingOn::Steps | WaitingOn::Readiness | WaitingOn::MaxParallel | WaitingOn::Lease => None,
    }
}

fn running_since(began: Option<&str>, now: i64) -> Stands {
    Stands {
        so_far: began
            .and_then(overcoil_protocol::time::parse_time)
            .map(|began| SoFar::Since { began, now }),
        ..Stands::of(strings::OUTCOME_RUNNING, StepLineMark::Running)
    }
}

const MINUTE_MS: i64 = 60_000;

/// The most chunks a running step's latest line is read from.
const LATEST_CHUNKS: u64 = 8;

/// The last line a running step's run wrote, and the output it was read at.
#[derive(Debug, Clone)]
pub(crate) struct LatestLine {
    seq: u64,
    line: String,
}

/// How far a step run's output had come when the core last read the run, and since when, by the
/// core's clock: none for output that was already there the first time.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OutputSeen {
    seq: u64,
    since: Option<i64>,
}

/// How a step stands, in words, and its mark.
pub(super) struct Stands {
    /// The words without the time or the count, which change with every second or item.
    pub phase: Cow<'static, str>,
    pub so_far: Option<SoFar>,
    pub mark: StepLineMark,
}

/// How far a running step is: since when, or how many of its items settled.
pub(super) enum SoFar {
    Since { began: i64, now: i64 },
    Items { done: usize, of: usize },
}

impl Stands {
    fn of(phase: impl Into<Cow<'static, str>>, mark: StepLineMark) -> Self {
        Self {
            phase: phase.into(),
            so_far: None,
            mark,
        }
    }

    /// "Running \u{b7} 6s", "Running \u{b7} 3 of 8", or the phase alone.
    pub(super) fn state(&self) -> String {
        let far = match self.so_far {
            Some(SoFar::Since { began, now }) => u64::try_from(now - began)
                .ok()
                .map(|ms| strings::short_duration(ms / 1000)),
            Some(SoFar::Items { done, of }) => Some(strings::result_items_done(done, of)),
            None => None,
        };
        match far {
            Some(far) => format!("{}{}{far}", self.phase, strings::SOURCE_SEPARATOR),
            None => self.phase.clone().into_owned(),
        }
    }
}

/// The flow's block in the version a run runs: `command.graph`'s while its executable digest is
/// the run's, otherwise read from the run's revision of the file, so a file edited since changes
/// nothing the run's result says. Where neither is there it is the file's as it is now.
#[derive(Debug, Clone)]
pub(crate) struct Outline {
    steps: BTreeMap<String, OutlineStep>,
    block: Map<String, Json>,
}

#[derive(Debug, Clone, Default)]
struct OutlineStep {
    scope: Option<String>,
    child: Option<String>,
    name: Option<String>,
    always: bool,
    /// Its place in written order, a scope's services before its inner steps.
    order: usize,
    /// Whether it runs once for each item of a list.
    fans_out: bool,
    /// How many seconds apart a poll checks.
    every: Option<u64>,
}

impl Outline {
    fn of_graph(graph: &CommandGraphResult) -> Self {
        let mut written = BTreeMap::new();
        collect_outline(graph.flow.get("steps"), None, &mut written);
        Self {
            steps: graph
                .steps
                .iter()
                .enumerate()
                .map(|(order, step)| {
                    let entry = OutlineStep {
                        scope: step.scope.clone(),
                        child: step.child.clone(),
                        name: None,
                        always: step.always,
                        order,
                        ..written.remove(&step.step).unwrap_or_default()
                    };
                    (step.step.clone(), entry)
                })
                .collect(),
            block: graph.flow.clone(),
        }
    }

    /// The flow block of a command file's bytes; none for a file that holds no valid flow.
    fn of_source(bytes: &[u8]) -> Option<Self> {
        let Some(overcoil_format::Document::V2(command)) =
            overcoil_format::parse_document(bytes).document
        else {
            return None;
        };
        let overcoil_format::v2::Run::Flow(flow) = command.run else {
            return None;
        };
        let block = flow.value.as_object()?.clone();
        let mut steps = BTreeMap::new();
        collect_outline(block.get("steps"), None, &mut steps);
        Some(Self { steps, block })
    }
}

/// Every step and service of a list of steps, by its name.
fn collect_outline(
    listed: Option<&Json>,
    scope: Option<&str>,
    into: &mut BTreeMap<String, OutlineStep>,
) {
    for member in listed.and_then(Json::as_array).into_iter().flatten() {
        let Some(id) = member.get("id").and_then(Json::as_str) else {
            continue;
        };
        let child = member.get("command").or_else(|| member.get("flow"));
        let text = |key: &str| child?.get(key)?.as_str().map(str::to_owned);
        let order = into.len();
        into.insert(
            id.to_owned(),
            OutlineStep {
                scope: scope.map(str::to_owned),
                child: text("id"),
                name: text("name"),
                always: member.get("always").and_then(Json::as_bool) == Some(true),
                order,
                fans_out: member.get("for_each").is_some_and(|each| !each.is_null()),
                every: member
                    .get("poll")
                    .and_then(|poll| poll.get("every_seconds"))
                    .and_then(Json::as_u64),
            },
        );
        collect_outline(member.get("services"), Some(id), into);
        collect_outline(member.get("steps"), Some(id), into);
    }
}

/// The flow's graph, or why there is none.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Graph {
    Read(Box<CommandGraphResult>),
    /// The runtime doesn't serve `command.graph`.
    Unserved,
    /// The runtime refused it: the flow's file can't be read now.
    Unread,
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Reads what a flow's run shows beside its record: its graph, its step rows and the runs
    /// they name. Any other run has none.
    fn read_flow_after(
        &mut self,
        run: &Run,
        held: Option<&FlowRunModel>,
    ) -> Result<Option<FlowRunModel>, ActionError> {
        if run.flow.is_none() {
            return Ok(None);
        }
        let graph = match ops::served(ops::command_graph(&mut self.client, &run.command.id)) {
            Ok(Some(graph)) => Graph::Read(Box::new(graph)),
            Ok(None) => Graph::Unserved,
            Err(ClientError::Refused(_)) => Graph::Unread,
            Err(other) => return Err(other.into()),
        };
        let mut flow = FlowRunModel {
            graph,
            outline: None,
            latest: BTreeMap::new(),
            steps: Vec::new(),
            runs: BTreeMap::new(),
            read_at: 0,
            parent_graph: None,
            offers: Vec::new(),
            results: BTreeMap::new(),
            kept: BTreeMap::new(),
        };
        if let Some(held) = held {
            flow.outline = held.outline.clone();
            flow.results = held.results.clone();
            flow.latest = held.latest.clone();
        }
        self.read_flow_rows(run, &mut flow)?;
        Ok(Some(flow))
    }

    /// What the menu and a result show of a flow's run: `read_flow_after`'s, with the flow's block as the run runs
    /// it. `held` is what an earlier read of the same run left: its block, which never changes,
    /// and the results of the steps that ended, so each is read once.
    pub(super) fn read_shown_flow(
        &mut self,
        run: &Run,
        held: Option<&FlowRunModel>,
    ) -> Result<Option<FlowRunModel>, ActionError> {
        let Some(mut flow) = self.read_flow_after(run, held)? else {
            return Ok(None);
        };
        if flow.outline.is_none() {
            flow.outline = self.read_outline(run, &flow.graph)?;
        }
        Ok(Some(flow))
    }

    /// Notes how far each run's output has come, from the records the core just read, so a step's
    /// latest line can say how old it is without asking the runtime when it was written.
    fn see_output<'a>(&mut self, runs: impl Iterator<Item = &'a Run>) {
        let now = self.config.clock.now();
        for run in runs {
            let seq = run.last_output_seq;
            let known = self.model.windows.output_seen.get(&run.run_id);
            if known.is_some_and(|seen| seen.seq == seq) {
                continue;
            }
            // Output found on a first look is as old as the run may be, unless it just started.
            let just_started = run
                .started_at
                .as_deref()
                .and_then(overcoil_protocol::time::parse_time)
                .is_some_and(|started| now - started < MINUTE_MS);
            let since = (known.is_some() || just_started).then_some(now);
            self.model
                .windows
                .output_seen
                .insert(run.run_id.clone(), OutputSeen { seq, since });
        }
    }

    /// Reads the last line each running step the result shows wrote: the run's last
    /// `LATEST_CHUNKS` chunks, in one call, and only when its record says it wrote more since. A
    /// run whose output the runtime no longer gives has none, and neither has a flow's, which
    /// has no output of its own.
    pub(super) fn read_latest_lines(&mut self, flow: &mut FlowRunModel) -> Result<(), ActionError> {
        let running: Vec<(String, u64)> = flow
            .shown_rows()
            .filter(|row| row.lane == StepLane::Active)
            .filter_map(|row| flow.runs.get(row.run_id.as_ref()?))
            .filter(|run| run.flow.is_none() && run.last_output_seq > 0)
            .map(|run| (run.run_id.clone(), run.last_output_seq))
            .collect();
        flow.latest
            .retain(|run_id, _| running.iter().any(|(id, _)| id == run_id));
        for (run_id, seq) in running {
            if flow.latest.get(&run_id).is_some_and(|held| held.seq == seq) {
                continue;
            }
            let params = RunOutputParams {
                run_id: run_id.clone(),
                after_seq: Some(seq.saturating_sub(LATEST_CHUNKS)),
                limit: Some(LATEST_CHUNKS),
                streams: None,
            };
            let chunks = match ops::run_output(&mut self.client, &params) {
                Ok(output) => output.chunks,
                Err(ClientError::Refused(_)) => {
                    flow.latest.remove(&run_id);
                    continue;
                }
                Err(other) => return Err(other.into()),
            };
            match crate::document::output::last_line(&chunks) {
                Some(line) => {
                    flow.latest.insert(run_id, LatestLine { seq, line });
                }
                // Blank lines alone leave the line before them.
                None => {
                    if let Some(held) = flow.latest.get_mut(&run_id) {
                        held.seq = seq;
                    }
                }
            }
        }
        Ok(())
    }

    fn read_outline(&mut self, run: &Run, graph: &Graph) -> Result<Option<Outline>, ActionError> {
        let current = match graph {
            Graph::Read(graph) => Some(graph.as_ref()),
            Graph::Unserved | Graph::Unread => None,
        };
        if let Some(graph) =
            current.filter(|graph| graph.executable_digest == run.executable_digest)
        {
            return Ok(Some(Outline::of_graph(graph)));
        }
        let source =
            ops::command_source_at(&mut self.client, &run.command.id, &run.full_file_revision);
        let ran = match source {
            Ok(source) if source.encoding == Encoding::Utf8 => {
                Outline::of_source(source.content.as_bytes())
            }
            Ok(_) | Err(ClientError::Refused(_)) => None,
            Err(other) => return Err(other.into()),
        };
        Ok(ran.or_else(|| current.map(Outline::of_graph)))
    }

    fn read_flow_rows(&mut self, run: &Run, flow: &mut FlowRunModel) -> Result<(), ActionError> {
        flow.steps = match ops::served(ops::run_steps(&mut self.client, &run.run_id)) {
            Ok(rows) => rows.unwrap_or_default(),
            Err(ClientError::Refused(_)) => Vec::new(),
            Err(other) => return Err(other.into()),
        };
        let went_on = run
            .flow
            .as_ref()
            .is_some_and(|facts| facts.continued_past_failure == Some(true));
        // The waiting steps the person opened, whose runs say how they answered.
        let opened: Vec<String> = {
            let shape = Shape::new(match &flow.graph {
                Graph::Read(graph) => Some(graph.as_ref()),
                Graph::Unserved | Graph::Unread => None,
            });
            flow.steps
                .iter()
                .filter(|row| waits_for_person(&shape, &row.step))
                .filter_map(|row| row.run_id.clone())
                .collect()
        };
        let mut named: Vec<String> = opened;
        if result::ended(run.state)
            && let Some(id) = flow.failed_row().and_then(|row| row.run_id.as_ref())
        {
            named.push(id.clone());
        }
        for row in &flow.steps {
            if row.lane == StepLane::Active
                && let Some(run_id) = &row.run_id
            {
                named.push(run_id.clone());
            }
            if let Some(waiting) = &row.waiting {
                named.extend(waiting.run_ids.iter().cloned());
            }
            // A hand-off's run, which its item's line says started and how it stands.
            if let Some(run_id) = &row.handed_off_run_id {
                named.push(run_id.clone());
            }
            if let Some(run_id) = row
                .duplicate_of
                .as_ref()
                .and_then(|held| held.run_id.as_ref())
            {
                named.push(run_id.clone());
            }
            if went_on
                && row.items.is_empty()
                && row.failed == Some(true)
                && let Some(run_id) = &row.run_id
            {
                named.push(run_id.clone());
            }
        }
        if let Some(parent) = &run.parent {
            named.push(parent.run_id.clone());
        }
        let mut runs = self.read_runs_named(named)?;
        // The flow runs that handed off the runs holding a deduplicated hand-off's key.
        let handed_off_by: Vec<String> = flow
            .steps
            .iter()
            .filter_map(|row| row.duplicate_of.as_ref()?.run_id.as_ref())
            .filter_map(|run_id| runs.get(run_id)?.parent.as_ref())
            .map(|parent| parent.run_id.clone())
            .filter(|run_id| !runs.contains_key(run_id))
            .collect();
        runs.extend(self.read_runs_named(handed_off_by)?);
        flow.parent_graph = self.read_parent_graph(run, &runs, flow.parent_graph.take())?;
        self.see_output(flow.steps.iter().filter_map(|row| {
            (row.lane == StepLane::Active).then(|| runs.get(row.run_id.as_ref()?))?
        }));
        flow.runs = runs;
        flow.offers = if flow.steps.iter().any(|row| row.offer_id.is_some()) {
            match ops::served(ops::offer_list(&mut self.client, Some(&run.run_id))) {
                Ok(listed) => listed.unwrap_or_default(),
                Err(ClientError::Refused(_)) => Vec::new(),
                Err(other) => return Err(other.into()),
            }
        } else {
            Vec::new()
        };
        self.read_step_results(run, flow)?;
        flow.read_at = self.config.clock.now();
        Ok(())
    }

    /// `result.get` of each step run that ran and hasn't been read, and once the flow's run
    /// ended, `artifact.list` of each whose result names deliverables. A run the runtime refuses
    /// or doesn't serve is left out.
    fn read_step_results(&mut self, run: &Run, flow: &mut FlowRunModel) -> Result<(), ActionError> {
        let ran: Vec<String> = flow
            .steps
            .iter()
            .filter(|row| row.settled == Some(StepSettled::Ran))
            .filter_map(|row| row.run_id.clone())
            .collect();
        for run_id in ran {
            if !flow.results.contains_key(&run_id) {
                match ops::served(ops::result_get(&mut self.client, &run_id)) {
                    Ok(Some(read)) => {
                        flow.results.insert(run_id.clone(), read);
                    }
                    Ok(None) | Err(ClientError::Refused(_)) => {}
                    Err(other) => return Err(other.into()),
                }
            }
            let delivers = flow
                .results
                .get(&run_id)
                .and_then(|read| read.result.as_ref())
                .and_then(|reported| reported.get("deliverables"))
                .and_then(Json::as_array)
                .is_some_and(|listed| !listed.is_empty());
            if delivers && result::ended(run.state) && !flow.kept.contains_key(&run_id) {
                match self.list_artifacts(&run_id) {
                    Ok(Some(listed)) => {
                        flow.kept.insert(run_id, listed);
                    }
                    Ok(None) | Err(ActionError::Client(ClientError::Refused(_))) => {}
                    Err(other) => return Err(other),
                }
            }
        }
        Ok(())
    }

    /// Adds to `shown` the files and links of the steps an ended flow shows, in row order: each
    /// step run's deliverables that outlived the flow, or lie in an output folder, and for a step
    /// that is a flow itself what that flow shows. A step whose files outlived the flow is shown
    /// also where the version that ran can't be read any more. `left` is what the
    /// window's texts have left.
    pub(super) fn read_step_files(
        &mut self,
        flow: &FlowRunModel,
        read: Option<&ResultGetResult>,
        left: &mut u64,
        shown: &mut ShownFiles,
    ) -> Result<(), ActionError> {
        let named = flow.shown_steps(read);
        for row in &flow.steps {
            let Some((run_id, read)) = row
                .run_id
                .as_ref()
                .and_then(|id| flow.results.get_key_value(id))
            else {
                continue;
            };
            let is_named = named.contains(&row.step.as_str());
            let mut files = result::deliverables(&self.model.support, run_id, read);
            files.retain(|file| match &file.artifact {
                Some(name) => flow.holds(run_id, name),
                None => is_named,
            });
            if !is_named && files.is_empty() {
                continue;
            }
            let run = match flow.runs.get(run_id) {
                Some(run) => run.clone(),
                None => match ops::run_status(&mut self.client, run_id) {
                    Ok(status) => status.run,
                    Err(ClientError::Refused(_)) => continue,
                    Err(other) => return Err(other.into()),
                },
            };
            if let Some(inner) = self.read_shown_flow(&run, None)? {
                self.read_step_files(&inner, Some(read), left, shown)?;
            }
            self.read_file_texts(&run, files, left, shown)?;
            if is_named {
                shown.reports.extend(result::reported(read).cloned());
            }
        }
        Ok(())
    }

    /// `run.status` of each run named, once each. A run the person can't read, or one the
    /// runtime no longer has, is left out.
    fn read_runs_named(
        &mut self,
        mut named: Vec<String>,
    ) -> Result<BTreeMap<String, Run>, ActionError> {
        named.sort();
        named.dedup();
        let mut runs = BTreeMap::new();
        for run_id in named {
            match ops::run_status(&mut self.client, &run_id) {
                Ok(status) => {
                    runs.insert(run_id, status.run);
                }
                Err(ClientError::Refused(_)) => {}
                Err(other) => return Err(other.into()),
            }
        }
        Ok(runs)
    }

    /// A sub-flow's parent's graph while the parent's first stop names a command of its own
    /// steps, kept from the last read while it is the same flow's; none for any other run.
    fn read_parent_graph(
        &mut self,
        run: &Run,
        runs: &BTreeMap<String, Run>,
        kept: Option<Box<CommandGraphResult>>,
    ) -> Result<Option<Box<CommandGraphResult>>, ActionError> {
        let Some(parent) = run
            .parent
            .as_ref()
            .filter(|parent| !parent.detached)
            .and_then(|parent| runs.get(&parent.run_id))
        else {
            return Ok(None);
        };
        let names_a_step = parent
            .flow
            .as_ref()
            .and_then(|facts| facts.stop.as_ref())
            .and_then(|stop| stop.command_id.as_deref())
            .is_some_and(|id| id != parent.command.id);
        if !names_a_step {
            return Ok(None);
        }
        if let Some(kept) = kept.filter(|graph| graph.command.id == parent.command.id) {
            return Ok(Some(kept));
        }
        match ops::served(ops::command_graph(&mut self.client, &parent.command.id)) {
            Ok(graph) => Ok(graph.map(Box::new)),
            Err(ClientError::Refused(_)) => Ok(None),
            Err(other) => Err(other.into()),
        }
    }
}

/// One entry of a flow's block as the graph or a preview lists it, in written order: what its
/// number in the outline depends on.
pub(super) struct OutlineEntry<'a> {
    pub(super) name: &'a str,
    /// The scope around it; none at the top level.
    pub(super) scope: Option<&'a str>,
    /// The steps of its list it follows, by its `needs` or by default.
    pub(super) follows: &'a [String],
    /// Whether it is a clean-up step.
    pub(super) always: bool,
    /// Whether it is a service, which starts in written order and so never branches.
    pub(super) service: bool,
}

/// An entry's number in the outline, and the branch it is lettered in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct OutlineNumber {
    /// "1", "3.1", "4a", "3.2b"; empty for one whose scope isn't listed before it.
    pub(super) number: String,
    /// The branch it sits in, counted from 1 in the outline's order: the steps that share its
    /// number, and a branching scope's inner entries with them. None outside one.
    pub(super) branch: Option<u64>,
}

/// Each entry's number in the outline, for entries in the outline's order: a top-level one counted
/// from 1, one in a scope counted under the scope's number, "3.1", and none for one whose scope
/// isn't listed before it. Scopes don't nest, so only a top-level entry numbers others.
///
/// Steps written one after another in the same list that follow the same steps, neither a
/// service nor one a clean-up step where the other isn't, run beside each other: they are
/// branches, and share one number with a letter each, "4a", "4b". A step's default is to follow
/// the one written before it, so only `needs` makes branches.
pub(super) fn outline_numbers(entries: &[OutlineEntry<'_>]) -> Vec<OutlineNumber> {
    // Each entry's first branch-mate: the entry that starts the run it joins, or itself.
    let mut first: Vec<usize> = Vec::with_capacity(entries.len());
    let mut last_in_list: BTreeMap<Option<&str>, usize> = BTreeMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let joins = last_in_list.get(&entry.scope).copied().filter(|&before| {
            let other = &entries[before];
            !entry.service
                && !other.service
                && entry.always == other.always
                && same_steps(entry.follows, other.follows)
        });
        first.push(joins.map_or(index, |before| first[before]));
        last_in_list.insert(entry.scope, index);
    }
    let mut size: BTreeMap<usize, usize> = BTreeMap::new();
    for &start in &first {
        *size.entry(start).or_default() += 1;
    }
    let mut top = 0;
    let mut branches = 0;
    // The number each run of branches takes, its letters so far and its branch, by its first entry.
    let mut runs: BTreeMap<usize, (String, usize, Option<u64>)> = BTreeMap::new();
    // Each listed scope's number, how many runs it numbered, and the branch it sits in.
    let mut scopes: BTreeMap<&str, (String, usize, Option<u64>)> = BTreeMap::new();
    let mut numbers = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let start = first[index];
        if start == index {
            let base = match entry.scope {
                None => {
                    top += 1;
                    Some((top.to_string(), None))
                }
                Some(scope) => scopes.get_mut(scope).map(|(number, count, branch)| {
                    *count += 1;
                    (format!("{number}.{count}"), *branch)
                }),
            };
            let Some((base, around)) = base else {
                numbers.push(OutlineNumber::default());
                continue;
            };
            let branch = if size.get(&start).copied().unwrap_or(1) > 1 {
                branches += 1;
                Some(branches)
            } else {
                None
            };
            // A branching scope's inner entries sit in its branch, whatever their own.
            runs.insert(start, (base, 0, around.or(branch)));
        }
        let Some((base, letters, branch)) = runs.get_mut(&start) else {
            numbers.push(OutlineNumber::default());
            continue;
        };
        let number = if size.get(&start).copied().unwrap_or(1) > 1 {
            *letters += 1;
            format!("{base}{}", branch_letter(*letters))
        } else {
            base.clone()
        };
        if entry.scope.is_none() {
            scopes.insert(entry.name, (number.clone(), 0, *branch));
        }
        numbers.push(OutlineNumber {
            number,
            branch: *branch,
        });
    }
    numbers
}

/// Whether two entries follow the same steps, in whatever order their `needs` lists them.
fn same_steps(one: &[String], other: &[String]) -> bool {
    let mut one: Vec<&String> = one.iter().collect();
    let mut other: Vec<&String> = other.iter().collect();
    one.sort();
    other.sort();
    one == other
}

/// A branch's letter by its place among its run, from 1: "a" to "z", then "aa".
fn branch_letter(place: usize) -> String {
    let mut letters = Vec::new();
    let mut rest = place;
    while rest > 0 {
        rest -= 1;
        letters.push(char::from(b'a' + (rest % 26) as u8));
        rest /= 26;
    }
    letters.iter().rev().collect()
}

/// What the graph says of each step: its place, its child, and its member of the flow block.
pub(super) struct Shape<'g> {
    pub(super) graph: Option<&'g CommandGraphResult>,
    /// Each step's graph entry and its number, by its name.
    steps: BTreeMap<&'g str, (&'g GraphStep, OutlineNumber)>,
    /// Each step's and service's member of the flow block, by its name.
    members: BTreeMap<String, &'g Map<String, Json>>,
}

impl<'g> Shape<'g> {
    pub(super) fn new(graph: Option<&'g CommandGraphResult>) -> Self {
        let mut steps = BTreeMap::new();
        let mut members = BTreeMap::new();
        if let Some(graph) = graph {
            let entries: Vec<OutlineEntry<'_>> = graph
                .steps
                .iter()
                .map(|step| OutlineEntry {
                    name: &step.step,
                    scope: step.scope.as_deref(),
                    follows: &step.follows,
                    always: step.always,
                    service: step.kind == StepKind::Service,
                })
                .collect();
            let numbers = outline_numbers(&entries);
            for (step, number) in graph.steps.iter().zip(numbers) {
                steps.insert(step.step.as_str(), (step, number));
            }
            collect_members(graph.flow.get("steps"), &mut members);
        }
        Self {
            graph,
            steps,
            members,
        }
    }

    pub(super) fn step(&self, name: &str) -> Option<&'g GraphStep> {
        self.steps.get(name).map(|(step, _)| *step)
    }

    pub(super) fn number(&self, name: &str) -> String {
        self.steps
            .get(name)
            .map(|(_, number)| number.number.clone())
            .unwrap_or_default()
    }

    pub(super) fn member(&self, name: &str) -> Option<&'g Map<String, Json>> {
        self.members.get(name).copied()
    }

    pub(super) fn child(&self, name: &str) -> Option<&'g overcoil_protocol::ops::GraphChild> {
        let graph = self.graph?;
        let id = self.step(name)?.child.as_deref()?;
        graph.children.iter().find(|child| child.command_id == id)
    }

    /// The child's title, or the step's name.
    pub(super) fn title(&self, name: &str) -> String {
        self.child(name)
            .and_then(|child| child.title.clone())
            .unwrap_or_else(|| name.to_owned())
    }
}

/// Every step and service member of a list of steps, inner steps and services included.
pub(super) fn collect_members<'g>(
    steps: Option<&'g Json>,
    into: &mut BTreeMap<String, &'g Map<String, Json>>,
) {
    for step in steps.and_then(Json::as_array).into_iter().flatten() {
        let Some(member) = step.as_object() else {
            continue;
        };
        if let Some(id) = member.get("id").and_then(Json::as_str) {
            into.insert(id.to_owned(), member);
        }
        collect_members(member.get("steps"), into);
        collect_members(member.get("services"), into);
    }
}

/// Whether the step is a waiting step: `person: wait` in its flow's block.
pub(super) fn waits_for_person(shape: &Shape<'_>, step: &str) -> bool {
    shape
        .member(step)
        .and_then(|member| member.get("person"))
        .and_then(Json::as_str)
        == Some("wait")
}

#[cfg(test)]
mod tests {
    use super::{OutlineEntry, OutlineNumber, branch_letter, outline_numbers};

    /// An entry of `scope` named `name` that follows `follows`.
    fn entry<'a>(name: &'a str, scope: Option<&'a str>, follows: &'a [String]) -> OutlineEntry<'a> {
        OutlineEntry {
            name,
            scope,
            follows,
            always: false,
            service: false,
        }
    }

    fn steps(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn numbered(numbers: &[OutlineNumber]) -> Vec<(&str, Option<u64>)> {
        numbers
            .iter()
            .map(|number| (number.number.as_str(), number.branch))
            .collect()
    }

    #[test]
    fn steps_that_follow_the_same_steps_share_a_number_with_a_letter_each() {
        let (none, one, two, three) = (steps(&[]), steps(&["a"]), steps(&["b"]), steps(&["c"]));
        let four = steps(&["c"]);
        let after = steps(&["d", "e"]);
        let numbers = outline_numbers(&[
            entry("a", None, &none),
            entry("b", None, &one),
            entry("c", None, &two),
            entry("d", None, &three),
            entry("e", None, &four),
            entry("f", None, &after),
        ]);
        assert_eq!(
            numbered(&numbers),
            [
                ("1", None),
                ("2", None),
                ("3", None),
                ("4a", Some(1)),
                ("4b", Some(1)),
                ("5", None)
            ]
        );
    }

    #[test]
    fn the_order_of_needs_doesnt_matter_and_a_step_between_ends_the_run() {
        let (none, both, reversed, other) = (
            steps(&[]),
            steps(&["a", "b"]),
            steps(&["b", "a"]),
            steps(&["a"]),
        );
        let numbers = outline_numbers(&[
            entry("a", None, &none),
            entry("b", None, &none),
            entry("c", None, &both),
            entry("d", None, &reversed),
            entry("e", None, &other),
            entry("f", None, &both),
        ]);
        assert_eq!(
            numbered(&numbers),
            [
                ("1a", Some(1)),
                ("1b", Some(1)),
                ("2a", Some(2)),
                ("2b", Some(2)),
                ("3", None),
                ("4", None)
            ]
        );
    }

    #[test]
    fn services_and_clean_up_steps_beside_other_steps_never_branch() {
        let none = steps(&[]);
        let numbers = outline_numbers(&[
            entry("scope", None, &none),
            OutlineEntry {
                service: true,
                ..entry("server", Some("scope"), &none)
            },
            OutlineEntry {
                service: true,
                ..entry("db", Some("scope"), &none)
            },
            entry("check", Some("scope"), &none),
            OutlineEntry {
                always: true,
                ..entry("tidy", None, &none)
            },
            OutlineEntry {
                always: true,
                ..entry("report", None, &none)
            },
        ]);
        assert_eq!(
            numbered(&numbers),
            [
                ("1", None),
                ("1.1", None),
                ("1.2", None),
                ("1.3", None),
                ("2a", Some(1)),
                ("2b", Some(1))
            ]
        );
    }

    #[test]
    fn a_branching_scopes_inner_steps_sit_in_its_branch_and_number_under_it() {
        let (none, one) = (steps(&[]), steps(&["a"]));
        let numbers = outline_numbers(&[
            entry("a", None, &none),
            entry("scope", None, &one),
            entry("inner", Some("scope"), &none),
            entry("beside", Some("scope"), &none),
            entry("b", None, &one),
            entry("lost", Some("unknown"), &none),
        ]);
        assert_eq!(
            numbered(&numbers),
            [
                ("1", None),
                ("2a", Some(1)),
                ("2a.1a", Some(1)),
                ("2a.1b", Some(1)),
                ("2b", Some(1)),
                ("", None)
            ]
        );
    }

    #[test]
    fn letters_run_past_z() {
        assert_eq!(
            [1, 2, 26, 27, 52, 53].map(branch_letter),
            ["a", "b", "z", "aa", "az", "ba"]
        );
    }
}
