//! A command's runs on its row in the Commands window (`spec/design/core-screens.md`, the Commands
//! window): Run's press, which shows the loader before the runtime answers; the row's line and
//! Stop while a run of the command is under way, whoever started it; and how a run that ended
//! while the window is open ended, for `SHOWS_MS`. A command the person allows several runs keeps
//! Run while its runs are under way, and its line counts them.
//!
//! Run is sent in two steps because a snapshot is published only once an action is over: the
//! press marks the command as starting and asks the shell, with `Effect::SendRun`, for
//! `WindowAction::CommandsSendRun`, which sends `run.request`.

use std::collections::BTreeSet;

use overcoil_protocol::ops::{CommandEntry, InvocationParams, Run, RunState};

use crate::client::{ClientError, ProtocolClient, ops};

use super::channel::ApprovalChannel;
use super::error::ActionError;
use super::model::{Model, WindowKind};
use super::state::{
    AppWindow, CommandRunLineView, CommandRunMark, DecisionPage, Effect, RowIcon,
    RowIconButtonView, WindowQuestionView,
};
use super::windows::{listed, run_button, run_off_reason};
use super::{Action, AppCore, WindowAction, labels, result, stop_run, strings};

/// From how many seconds of a run its line leaves out "several at once", which then no longer
/// fits beside the time in the row's column: "Running · 10m 12s", and "Stopping · 1m 12s", whose
/// word is wider. Once out it stays out, so the line never changes back and forth as it counts.
const SEVERAL_UNTIL_SECONDS: u64 = 600;
const SEVERAL_UNTIL_SECONDS_STOPPING: u64 = 60;

/// How long a row says how a run ended, in milliseconds.
const SHOWS_MS: i64 = 6000;

/// Whether a command's row shows the run as under way: from when it waits for a free place until
/// it ends. One that waits for the person is not yet.
pub(crate) fn under_way(run: &Run) -> bool {
    matches!(
        run.state,
        RunState::Queued | RunState::Starting | RunState::Running
    )
}

/// What a command's row shows of its runs.
pub(crate) struct RowParts {
    pub line: Option<CommandRunLineView>,
    /// Run, its loader or Stop.
    pub button: RowIconButtonView,
    pub stop_question: Option<WindowQuestionView>,
}

/// The records of the command's listed runs, newest first, as the menu lists runs: a flow's step
/// is its flow's.
fn runs_of<'m>(model: &'m Model, command_id: &str) -> impl Iterator<Item = &'m Run> {
    model
        .windows
        .runs
        .iter()
        .filter(|entry| listed(model, entry))
        .filter_map(|entry| {
            model
                .windows
                .records
                .get(entry.run_id.as_deref()?)?
                .as_ref()
        })
        .filter(move |run| run.command.id == command_id)
}

/// Whether the person allows the command several runs at once.
pub(crate) fn several(model: &Model, command_id: &str) -> bool {
    model
        .command(command_id)
        .is_some_and(|entry| entry.core.allow_parallel_runs)
}

/// Whether the command's row lets it run several times at once: the person allows it, and the row
/// has Run, which one that waits for approval doesn't.
pub(crate) fn row_several(entry: &CommandEntry) -> bool {
    entry.core.allow_parallel_runs
        && (entry.core.disabled || !super::decision::command_waits(entry))
}

/// Whether the row's line says how many of the command's runs run instead of one's time.
pub(crate) fn counts_runs(model: &Model, command_id: &str) -> bool {
    model.command(command_id).is_some_and(row_several) && running(model, command_id).count() > 1
}

fn running<'m>(model: &'m Model, command_id: &str) -> impl Iterator<Item = &'m Run> {
    runs_of(model, command_id).filter(|run| run.state == RunState::Running)
}

/// The row's line and its button: the newest run under way with Stop, then Run, or its loader
/// while a press isn't answered, under the newest end the row still says. A command that allows
/// several runs has its own ([`several_line`]), and always Run.
pub(crate) fn row_parts(
    model: &Model,
    entry: &CommandEntry,
    command_id: &str,
    title: &str,
) -> RowParts {
    if row_several(entry) {
        return RowParts {
            line: several_line(model, command_id),
            button: pressable(model, entry, command_id),
            stop_question: None,
        };
    }
    if let Some(run) = runs_of(model, command_id).find(|run| under_way(run)) {
        let (button, stop_question) = stop_run::commands_parts(model, run, title);
        return RowParts {
            line: Some(under_way_line(
                model,
                run,
                model.windows.flow_steps.get(&run.run_id).copied(),
            )),
            button,
            stop_question,
        };
    }
    RowParts {
        line: runs_of(model, command_id)
            .find(|run| shows_end(model, &run.run_id))
            .map(end_line),
        button: pressable(model, entry, command_id),
        stop_question: None,
    }
}

/// Run, or its loader while a press isn't answered.
fn pressable(model: &Model, entry: &CommandEntry, command_id: &str) -> RowIconButtonView {
    let run = run_button(model, entry, command_id);
    if model.windows.starting.contains(command_id) {
        RowIconButtonView {
            icon: RowIcon::Starting,
            action: None,
            ..run
        }
    } else {
        run
    }
}

/// The line of a command that allows several runs: how its latest run to end ended, while the
/// row still says it and no run under way was asked for since; then the one that runs, or how
/// many do, or that the newest waits to start.
fn several_line(model: &Model, command_id: &str) -> Option<CommandRunLineView> {
    let newest = runs_of(model, command_id).find(|run| under_way(run));
    let at = |time: &str| overcoil_protocol::time::parse_time(time);
    let end = runs_of(model, command_id)
        .filter(|run| shows_end(model, &run.run_id))
        .max_by_key(|run| run.ended_at.as_deref().and_then(at))
        .filter(|ended| {
            newest.is_none_or(|run| at(&run.requested_at) <= ended.ended_at.as_deref().and_then(at))
        });
    if let Some(run) = end {
        return Some(end_line(run));
    }
    let count = running(model, command_id).count();
    let shown = running(model, command_id).next().or(newest)?;
    let line = under_way_line(model, shown, None);
    let words = if count > 1 {
        strings::commands_window_several(&strings::commands_window_running(count))
    } else {
        let until = if line.mark == CommandRunMark::Stopping {
            SEVERAL_UNTIL_SECONDS_STOPPING
        } else {
            SEVERAL_UNTIL_SECONDS
        };
        if elapsed(model, shown).is_some_and(|seconds| seconds >= until) {
            line.words
        } else {
            strings::commands_window_several(&line.words)
        }
    };
    Some(CommandRunLineView { words, ..line })
}

fn elapsed(model: &Model, run: &Run) -> Option<u64> {
    result::elapsed_seconds(run.started_at.as_deref()?, model.now)
}

/// The line about a run under way, with the step a flow is at.
fn under_way_line(model: &Model, run: &Run, step: Option<(usize, usize)>) -> CommandRunLineView {
    let elapsed = elapsed(model, run);
    let (mark, words) = if super::cleanup::stopping(run) {
        (
            CommandRunMark::Stopping,
            strings::commands_window_under_way(strings::STOPPING, None, elapsed),
        )
    } else if run.state == RunState::Running {
        (
            CommandRunMark::Running,
            strings::commands_window_under_way(strings::OUTCOME_RUNNING, step, elapsed),
        )
    } else {
        (
            CommandRunMark::Waiting,
            labels::run_outcome_words(run.state, None).0.to_owned(),
        )
    };
    CommandRunLineView {
        run_id: run.run_id.clone(),
        mark,
        words,
        open: None,
    }
}

fn end_line(run: &Run) -> CommandRunLineView {
    let mut words = labels::run_outcome_words(run.state, None).0.to_owned();
    let took = run
        .started_at
        .as_deref()
        .zip(run.ended_at.as_deref())
        .and_then(|(started, ended)| {
            result::elapsed_seconds(started, overcoil_protocol::time::parse_time(ended)?)
        });
    if let Some(seconds) = took.filter(|_| run.state == RunState::Succeeded) {
        words.push_str(strings::SOURCE_SEPARATOR);
        words.push_str(&strings::result_took(seconds));
    }
    CommandRunLineView {
        run_id: run.run_id.clone(),
        mark: match run.state {
            RunState::Succeeded => CommandRunMark::Finished,
            RunState::Cancelled => CommandRunMark::Stopped,
            _ => CommandRunMark::Failed,
        },
        words,
        open: Some(Action::from(WindowAction::OpenResult {
            run_id: run.run_id.clone(),
        })),
    }
}

/// Whether the row still says how the run ended, in the snapshot derived at `model.now`.
fn shows_end(model: &Model, run_id: &str) -> bool {
    model
        .windows
        .ends_seen
        .get(run_id)
        .copied()
        .flatten()
        .is_some_and(|at| model.now < at + SHOWS_MS)
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Run now: the button shows its loader and takes no second press, and the shell sends
    /// `CommandsSendRun` once that is drawn.
    pub(super) fn commands_run(&mut self, command_id: String) -> Result<(), ActionError> {
        self.window_idle()?;
        self.runnable(&command_id)?;
        if !self.model.windows.starting.insert(command_id.clone()) {
            return Err(ActionError::NotRunnable(command_id));
        }
        self.model.windows.refusal = None;
        self.model.effects.push(Effect::SendRun { command_id });
        Ok(())
    }

    /// The command, while its row's Run is on.
    fn runnable(&self, command_id: &str) -> Result<CommandEntry, ActionError> {
        let entry = self.command_entry(command_id)?;
        if run_off_reason(&self.model, &entry).is_some() {
            return Err(ActionError::NotRunnable(command_id.to_owned()));
        }
        Ok(entry)
    }

    /// The pressed Run's request: `run.request` as the app with no input, so each input takes its
    /// declared default, as a Stream Deck key asks. A run that waits for Touch ID opens its page
    /// in the decision window, which asks at once as a Needs you row does; any other run shows on
    /// its row and in the menu, and nothing else opens. A refusal is the window's line, and the
    /// window stays open. Whatever the answer, the button's loader ends with it.
    pub(super) fn commands_send_run(&mut self, command_id: &str) -> Result<(), ActionError> {
        if !self.model.windows.starting.remove(command_id) {
            return Err(ActionError::NotRunnable(command_id.to_owned()));
        }
        let entry = self.runnable(command_id)?;
        let params = InvocationParams {
            command: command_id.to_owned(),
            inputs: overcoil_protocol::ops::Inputs::new(),
            expected_schema_digest: entry.core.schema_digest.clone(),
        };
        let request_id = self.next_request_id();
        match ops::run_request(&mut self.client, &params, request_id) {
            Ok(requested) if requested.state == RunState::AwaitingConfirmation => {
                self.refresh()?;
                self.asked = Some(AppWindow::Decisions);
                self.open_run_page(DecisionPage::Run {
                    run_id: requested.run_id,
                })
            }
            Ok(_) => self.refresh(),
            Err(ClientError::Refused(error)) => {
                self.model.windows.refusal = Some((WindowKind::Commands, error.message.clone()));
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The runs that ended before the Commands window opened say nothing in it.
    pub(super) fn pass_over_run_ends(&mut self) {
        self.model.windows.ends_seen = self
            .ended_runs()
            .into_iter()
            .map(|run_id| (run_id, None))
            .collect();
    }

    /// After each read while the Commands window is open: a listed run seen ended for the first
    /// time says so on its command's row from now, unless it never got under way, as one the
    /// person declined. `were_under_way` is the runs the read before showed under way.
    pub(super) fn note_run_ends(&mut self, were_under_way: &BTreeSet<String>) {
        if !self.model.windows.commands_open {
            return;
        }
        let now = self.config.clock.now();
        let ended = self.ended_runs();
        let windows = &mut self.model.windows;
        windows.ends_seen.retain(|run_id, _| ended.contains(run_id));
        let mut shown = false;
        for run_id in ended {
            if windows.ends_seen.contains_key(&run_id) {
                continue;
            }
            let ran = were_under_way.contains(&run_id)
                || windows
                    .records
                    .get(&run_id)
                    .and_then(Option::as_ref)
                    .is_some_and(|run| run.started_at.is_some());
            shown |= ran;
            windows.ends_seen.insert(run_id, ran.then_some(now));
        }
        if shown {
            self.model.effects.push(Effect::EndRunShownAfter {
                ms: SHOWS_MS.unsigned_abs(),
            });
        }
    }

    /// The listed runs whose record says they ended.
    fn ended_runs(&self) -> BTreeSet<String> {
        self.model
            .windows
            .records
            .values()
            .flatten()
            .filter(|run| result::ended(run.state))
            .map(|run| run.run_id.clone())
            .collect()
    }
}
