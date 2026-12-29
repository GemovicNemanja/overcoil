//! When the running times the snapshot shows next read differently, by surface
//! (`spec/design/core-screens.md`, a run's time so far). The words are the core's, counted from
//! each run's start to the instant of the derivation, so they change only with a new snapshot. The
//! shell asks for one with `Action::CountRunning` at the instant named here, while the surface is
//! on the screen; the runtime is read at the timer's own pace.

use overcoil_protocol::ops::Run;

use super::model::Model;
use super::result;
use super::state::{RunningSurface, RunningTimeView, State};

/// Each surface of `state` that shows a running time, with the first instant one changes.
pub(crate) fn derive(model: &Model, state: &State) -> Vec<RunningTimeView> {
    let record = |run_id: &str| model.windows.records.get(run_id)?.as_ref();
    let menu = state
        .menu
        .iter()
        .flat_map(|menu| &menu.running)
        .filter_map(|row| record(&row.run_id));
    let commands = state
        .commands_window
        .iter()
        .flat_map(|window| &window.folders)
        .flat_map(|folder| &folder.rows)
        // A line that says how many run says no time.
        .filter(|row| !super::command_runs::counts_runs(model, &row.command_id))
        .filter_map(|row| record(&row.run_line.as_ref()?.run_id));
    // A result shows its run's time, and a flow's the times of the steps that run and
    // the ages of their latest lines.
    let shown = model
        .windows
        .result
        .iter()
        .filter(|_| state.result_window.is_some())
        .flat_map(|open| {
            let steps = open
                .run
                .flow
                .iter()
                .flat_map(|flow| flow.counting_since(&open.run.run, model.now));
            began(&open.run.run).into_iter().chain(steps)
        });
    let ages = model
        .windows
        .result
        .iter()
        .filter(|_| state.result_window.is_some())
        .flat_map(|open| {
            let flow = open.run.flow.iter();
            flow.flat_map(|flow| flow.ages_change(model, &open.run.run))
        });
    [
        (
            RunningSurface::Menu,
            first_change(menu.filter_map(began), model.now),
        ),
        (
            RunningSurface::Commands,
            first_change(commands.filter_map(began), model.now),
        ),
        (
            RunningSurface::Result,
            first_change(shown, model.now).into_iter().chain(ages).min(),
        ),
    ]
    .into_iter()
    .filter_map(|(surface, changes_at)| {
        changes_at.map(|changes_at| RunningTimeView {
            surface,
            changes_at,
        })
    })
    .collect()
}

fn first_change(began: impl Iterator<Item = i64>, now: i64) -> Option<i64> {
    began.map(|began| next_change(began, now)).min()
}

/// When a run under way started; none for one that ended or hasn't started.
fn began(run: &Run) -> Option<i64> {
    if result::ended(run.state) {
        return None;
    }
    overcoil_protocol::time::parse_time(run.started_at.as_deref()?)
}

/// When `strings::short_duration` next says something else of the time since `started`: at its
/// next whole second, or its next whole minute from an hour on.
fn next_change(started: i64, now: i64) -> i64 {
    if now < started {
        return started;
    }
    let ran = now - started;
    let step = if ran < 3_600_000 { 1000 } else { 60_000 };
    started + (ran / step + 1) * step
}
