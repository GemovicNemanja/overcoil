//! A stopped flow's clean-up (`spec/design/core-screens.md`, Skip clean-up): the decision window's
//! page for a flow that a cancellation or a withdrawn requester stopped while a clean-up step is
//! left, opened only from the flow's row in the menu's Running. It waits for nothing, so it is no
//! page of Needs you and never opens by itself. Its decision, Skip clean-up, is
//! `decision.skip_cleanup`, with presence only when the settings file asks it
//! (`spec/policy/decisions.md`, `spec/policy/presence.md`); Let it clean up closes
//! it and decides nothing.

use std::collections::BTreeSet;

use overcoil_protocol::ops::{
    ClientKind, CommandGraphResult, FlowStopCause, Run, RunState, StepLane, StepRow, StepSettled,
    WaitingOn,
};
use overcoil_protocol::presence::PresenceDecision;

use super::decision::Parts;
use super::flow_run::{FlowRunModel, Graph};
use super::model::Model;
use super::state::{
    CleanupPageView, DecisionBody, DecisionStepLineView, StatusPart, StepLineMark, TimeStyle,
};
use super::status::{time, words};
use super::{labels, result, strings};

/// Whether a run under way is stopping: a flow's run that a stop has reached, or any run whose
/// cancellation the runtime recorded, until it ends. It reads "Stopping" in place of "Running"
/// (`spec/design/core-screens.md`, run outcomes).
pub(crate) fn stopping(run: &Run) -> bool {
    matches!(run.state, RunState::Starting | RunState::Running)
        && (run.cancellation.is_some()
            || run.flow.as_ref().is_some_and(|facts| facts.stop.is_some()))
}

/// The read flow's run whose clean-up the page shows: one a cancellation or a withdrawn requester
/// stopped, the only stops after which clean-up steps still run (`spec/policy/flows.md`, clean-up
/// steps after a stop), with its graph read and a clean-up step at any depth not settled yet.
fn cleaning_up<'m>(model: &'m Model, run_id: &str) -> Option<(&'m Run, &'m FlowRunModel)> {
    let run = model.windows.records.get(run_id)?.as_ref()?;
    if !stopping(run) {
        return None;
    }
    let cause = run.flow.as_ref()?.stop.as_ref()?.cause;
    if !matches!(
        cause,
        FlowStopCause::Cancellation | FlowStopCause::RequesterWithdrawn
    ) {
        return None;
    }
    let flow = model.windows.flows.get(run_id)?;
    let Graph::Read(graph) = &flow.graph else {
        return None;
    };
    let cleanup = cleanup_steps(graph);
    flow.steps
        .iter()
        .any(|row| cleanup.contains(row.step.as_str()) && row.lane != StepLane::Settled)
        .then_some((run, flow))
}

/// Whether the page shows for this flow's run: it is stopping and a clean-up step is left.
pub(crate) fn offered(model: &Model, run_id: &str) -> bool {
    cleaning_up(model, run_id).is_some()
}

/// The graph's clean-up steps, at any depth.
fn cleanup_steps(graph: &CommandGraphResult) -> BTreeSet<&str> {
    graph
        .steps
        .iter()
        .filter(|step| step.always)
        .map(|step| step.step.as_str())
        .collect()
}

/// Who stopped the flow, as its line says it before when: the person, for a cancellation the
/// app asked for or a requester the person withdrew; the client that cancelled it by the name
/// it goes by; or nobody named when nothing says who.
fn stopped_by(model: &Model, run: &Run) -> String {
    let Some(stop) = run.flow.as_ref().and_then(|facts| facts.stop.as_ref()) else {
        return strings::STOPPED_BY_NOBODY_KNOWN.to_owned();
    };
    if stop.cause == FlowStopCause::RequesterWithdrawn {
        return strings::STOPPED_BY_YOU.to_owned();
    }
    let Some(principal) = run
        .cancellation
        .as_ref()
        .and_then(|cancellation| cancellation.principal_id.as_deref())
    else {
        return strings::STOPPED_BY_NOBODY_KNOWN.to_owned();
    };
    // The person is the app principal; a client goes by its name.
    let listed = model
        .windows
        .clients
        .iter()
        .flatten()
        .find(|client| client.principal_id == principal)
        .map(|client| {
            (
                client.kind == ClientKind::App,
                labels::client_label(&client.name),
            )
        });
    // A client the listing leaves out may still be the one that asked for the flow.
    let requester = (run.requested_by.principal_id.as_deref() == Some(principal)).then(|| {
        (
            result::is_app(&run.requested_by),
            result::principal_name(&run.requested_by),
        )
    });
    // `client.list` leaves out only the app principal and principals that never connected, so
    // a principal it doesn't list that cancelled a run is the app's: the person stopped it.
    let unlisted_is_app = model
        .windows
        .clients
        .is_some()
        .then_some((true, String::new()));
    match listed.or(requester).or(unlisted_is_app) {
        Some((true, _)) => strings::STOPPED_BY_YOU.to_owned(),
        Some((false, name)) => strings::stopped_by(&name),
        None => strings::STOPPED_BY_NOBODY_KNOWN.to_owned(),
    }
}

/// A step's row title: its child's title as the command list or the graph names it, or the
/// step's own name.
fn row_title(model: &Model, graph: &CommandGraphResult, step: &str) -> String {
    super::decision::child_title_in(model, graph, step).unwrap_or_else(|| step.to_owned())
}

/// How long a settled row took, from when it began to when it settled.
pub(super) fn took(row: &StepRow) -> Option<u64> {
    let began = row.began_at.as_deref()?;
    let settled = overcoil_protocol::time::parse_time(row.settled_at.as_deref()?)?;
    result::elapsed_seconds(began, settled)
}

/// A settled row's words and mark: done with its routine's summary or how long it took, failed,
/// stopped when the stop cancelled its run or kept it from starting, or skipped otherwise.
fn settled(flow: &FlowRunModel, row: &StepRow) -> (String, StepLineMark) {
    let stopped = row.run_state == Some(RunState::Cancelled)
        || (row.settled == Some(StepSettled::Skipped)
            && row.reason.as_deref() == Some("flow_stopped"));
    if stopped {
        return (strings::STEP_STOPPED.to_owned(), StepLineMark::Stopped);
    }
    if row.failed == Some(true) {
        return (strings::STEP_FAILED.to_owned(), StepLineMark::Failed);
    }
    if row.settled == Some(StepSettled::Skipped) {
        return (strings::STEP_SKIPPED.to_owned(), StepLineMark::Stopped);
    }
    let summary = row
        .run_id
        .as_ref()
        .and_then(|run| flow.results.get(run))
        .and_then(|read| read.result.as_ref())
        .and_then(super::result::summary);
    let state = summary
        .or_else(|| took(row).map(strings::short_duration))
        .unwrap_or_else(|| strings::STEP_DONE.to_owned());
    (state, StepLineMark::Done)
}

fn line(number: String, title: String, state: String, mark: StepLineMark) -> DecisionStepLineView {
    DecisionStepLineView {
        number,
        title,
        state,
        waiting: mark == StepLineMark::Waiting,
        mark,
    }
}

/// The page's parts: "Release · started 9:02 · Codex stopped it 1 min ago", "Release is cleaning
/// up", the flow's other top-level steps as the stop left them, then its clean-up steps numbered,
/// the one that runs with how long it has run.
pub(super) fn parts(model: &Model, run_id: &str) -> Option<Parts> {
    let (run, flow) = cleaning_up(model, run_id)?;
    let Graph::Read(graph) = &flow.graph else {
        return None;
    };
    let title = model.summary_title(&run.command);
    let mut asked: Vec<StatusPart> = vec![words(title.clone())];
    if let Some(started) = &run.started_at {
        asked.push(words(strings::SOURCE_SEPARATOR));
        asked.push(words(strings::STEP_STARTED));
        asked.push(time(started, TimeStyle::Clock));
    }
    if let Some(stop) = run.flow.as_ref().and_then(|facts| facts.stop.as_ref()) {
        asked.push(words(strings::SOURCE_SEPARATOR));
        asked.push(words(stopped_by(model, run)));
        asked.push(time(&stop.at, TimeStyle::Relative));
    }
    let cleanup = cleanup_steps(graph);
    let top: BTreeSet<&str> = graph
        .steps
        .iter()
        .filter(|step| step.scope.is_none())
        .map(|step| step.step.as_str())
        .collect();
    let rows = flow
        .steps
        .iter()
        .filter(|row| row.items.is_empty() && top.contains(row.step.as_str()));
    let mut steps = Vec::new();
    let mut cleanup_lines = Vec::new();
    for row in rows {
        let row_title = row_title(model, graph, &row.step);
        if cleanup.contains(row.step.as_str()) {
            let number = (cleanup_lines.len() + 1).to_string();
            let (state, mark) = match row.lane {
                StepLane::Settled => settled(flow, row),
                StepLane::Active => (
                    row.began_at
                        .as_deref()
                        .and_then(|began| result::elapsed_seconds(began, model.now))
                        .map(strings::step_running_for)
                        .unwrap_or_else(|| strings::OUTCOME_RUNNING.to_owned()),
                    StepLineMark::Running,
                ),
                StepLane::Parked
                    if row
                        .waiting
                        .as_ref()
                        .is_some_and(|waiting| waiting.on == WaitingOn::Person) =>
                {
                    (strings::STEP_WAITING.to_owned(), StepLineMark::Waiting)
                }
                StepLane::Parked | StepLane::Pending => (String::new(), StepLineMark::Ahead),
            };
            cleanup_lines.push(line(number, row_title, state, mark));
        } else {
            let number = (steps.len() + 1).to_string();
            // A step the stop hasn't settled yet is being stopped.
            let (state, mark) = match row.lane {
                StepLane::Settled => settled(flow, row),
                _ => (strings::STOPPING.to_owned(), StepLineMark::Stopped),
            };
            steps.push(line(number, row_title, state, mark));
        }
    }
    Some(Parts {
        asked,
        title: strings::cleaning_up(&title),
        body: DecisionBody::Cleanup {
            cleanup: CleanupPageView {
                steps,
                cleanup_label: strings::CLEANUP_LABEL.to_owned(),
                cleanup: cleanup_lines,
            },
        },
        footer: strings::skipping_cleanup(&title),
        dismiss: strings::LET_IT_CLEAN_UP,
        decide: Some((
            strings::SKIP_CLEANUP.to_owned(),
            model.presence.asks(PresenceDecision::SkipCleanup),
        )),
        refusal: None,
        noted: false,
    })
}
