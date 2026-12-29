//! Stopping a run from the app (`spec/design/core-screens.md`, stopping a run): Stop on a running
//! row of the menu, on a command's row in the Commands window and in the footer of a result under
//! way asks first, in place, and its Stop sends `run.cancel` as the app principal, which holds
//! `runs.cancel_all`. It is no human decision, so it takes no Touch ID and never reaches the
//! approval channel's decisions: the cancellation is the one an agent's `run_cancel` asks for,
//! and a flow still runs its clean-up steps after it.

use overcoil_protocol::ops::{Run, RunState};

use crate::client::{ClientError, ProtocolClient, ops};

use super::channel::ApprovalChannel;
use super::error::ActionError;
use super::model::{Model, StopRunAsk, StopRunPlace, WindowKind};
use super::state::{Effect, RowIcon, RowIconButtonView, WindowButtonView, WindowQuestionView};
use super::windows::{button, icon_button};
use super::{Action, AppCore, WindowAction, strings};

/// Whether Stop is offered for the run: it is under way and no stop has reached it yet.
pub(crate) fn offered(run: &Run) -> bool {
    matches!(run.state, RunState::Starting | RunState::Running) && !super::cleanup::stopping(run)
}

/// Whether Stop is offered on a command's row for the run: as `offered`, and for one that still
/// waits for a free place, which the stop keeps from starting.
fn offered_in_row(run: &Run) -> bool {
    run.state == RunState::Queued || offered(run)
}

/// The question, while it asks about `run_id` at `at`: its title names the command.
fn question(
    model: &Model,
    run_id: &str,
    at: StopRunPlace,
    title: &str,
) -> Option<WindowQuestionView> {
    let ask = model.windows.stop_run.as_ref()?;
    if ask.run_id != run_id || ask.at != at {
        return None;
    }
    let stage = &model.windows.stage;
    Some(WindowQuestionView {
        title: strings::stop_run_title(title),
        message: strings::STOP_RUN_MESSAGE.to_owned(),
        confirm: button(
            strings::STOP_RUN,
            Action::from(WindowAction::ConfirmStopRun),
            false,
            stage,
        ),
        cancel: button(
            strings::CANCEL,
            Action::from(WindowAction::CancelStopRun),
            false,
            stage,
        ),
    })
}

/// A running row's Stop and its question, for the run the row shows; neither for a run that is
/// stopping, or whose record the core hasn't read.
pub(crate) fn menu_parts(
    model: &Model,
    record: Option<&Run>,
    title: &str,
) -> (Option<RowIconButtonView>, Option<WindowQuestionView>) {
    let Some(run) = record.filter(|run| offered(run)) else {
        return (None, None);
    };
    let stop = icon_button(
        RowIcon::Stop,
        strings::STOP_RUN,
        Action::from(WindowAction::MenuStopRun {
            run_id: run.run_id.clone(),
        }),
        false,
        &model.windows.stage,
    );
    let asks = question(model, &run.run_id, StopRunPlace::Menu, title);
    (Some(stop), asks)
}

/// A command row's Stop, in Run's place, and its question, for the run under way the row shows.
/// A run that is stopping keeps the button, off and saying so, so the row keeps its actions where
/// they are.
pub(crate) fn commands_parts(
    model: &Model,
    run: &Run,
    title: &str,
) -> (RowIconButtonView, Option<WindowQuestionView>) {
    let stop = icon_button(
        RowIcon::Stop,
        strings::STOP_RUN,
        Action::from(WindowAction::CommandsStopRun {
            run_id: run.run_id.clone(),
        }),
        false,
        &model.windows.stage,
    );
    if !offered_in_row(run) {
        let stopping = RowIconButtonView {
            help: strings::STOPPING.to_owned(),
            action: None,
            hint: Some(strings::STOPPING.to_owned()),
            ..stop
        };
        return (stopping, None);
    }
    (
        stop,
        question(model, &run.run_id, StopRunPlace::Commands, title),
    )
}

/// A result's Stop and its question, for a run under way that isn't stopping: Stop while nothing
/// asks, and the question in its place while it does.
pub(crate) fn result_parts(
    model: &Model,
    run: &Run,
    title: &str,
) -> (Option<WindowButtonView>, Option<WindowQuestionView>) {
    if !offered(run) {
        return (None, None);
    }
    match question(model, &run.run_id, StopRunPlace::Result, title) {
        Some(asks) => (None, Some(asks)),
        None => (
            Some(button(
                strings::STOP_RUN,
                Action::from(WindowAction::ResultStopRun),
                false,
                &model.windows.stage,
            )),
            None,
        ),
    }
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Stop on a running row of the menu: the question, under that row. It opens nothing, so
    /// the menu stays open.
    pub(super) fn menu_stop_run(&mut self, run_id: String) -> Result<(), ActionError> {
        self.window_idle()?;
        let stoppable = self
            .model
            .windows
            .records
            .get(&run_id)
            .and_then(Option::as_ref)
            .is_some_and(offered);
        if !stoppable {
            return Err(ActionError::NotStoppable(run_id));
        }
        self.model.windows.stop_run = Some(StopRunAsk {
            run_id,
            at: StopRunPlace::Menu,
        });
        Ok(())
    }

    /// Stop on a command's row: the question, under that row.
    pub(super) fn commands_stop_run(&mut self, run_id: String) -> Result<(), ActionError> {
        self.window_idle()?;
        let stoppable = self
            .model
            .windows
            .records
            .get(&run_id)
            .and_then(Option::as_ref)
            .is_some_and(offered_in_row);
        if !self.model.windows.commands_open || !stoppable {
            return Err(ActionError::NotStoppable(run_id));
        }
        self.model.windows.stop_run = Some(StopRunAsk {
            run_id,
            at: StopRunPlace::Commands,
        });
        self.model.windows.refusal = None;
        Ok(())
    }

    /// Stop in a result's footer: the question, above the footer, for the window's run.
    pub(super) fn result_stop_run(&mut self) -> Result<(), ActionError> {
        self.window_idle()?;
        let run = &self
            .model
            .windows
            .result
            .as_ref()
            .ok_or(ActionError::NoResultOpen)?
            .run
            .run;
        if !offered(run) {
            return Err(ActionError::NotStoppable(run.run_id.clone()));
        }
        self.model.windows.stop_run = Some(StopRunAsk {
            run_id: run.run_id.clone(),
            at: StopRunPlace::Result,
        });
        self.model.windows.refusal = None;
        Ok(())
    }

    /// Cancel in the question: nothing is sent.
    pub(super) fn cancel_stop_run(&mut self) -> Result<(), ActionError> {
        self.model
            .windows
            .stop_run
            .take()
            .ok_or(ActionError::NoStopRunQuestion)?;
        Ok(())
    }

    /// Stop in the question: `run.cancel` for its run, at once and with no Touch ID. The
    /// question closes whatever the runtime answers, and the menu and the result read the run
    /// again, so a run the stop reached reads "Stopping" and one that ended meanwhile, which the
    /// runtime answers `not_needed`, shows how it ended. A refusal is the line of the window that
    /// asked; in the menu, which has no line, it goes to the log.
    pub(super) fn confirm_stop_run(&mut self) -> Result<(), ActionError> {
        self.window_idle()?;
        let ask = self
            .model
            .windows
            .stop_run
            .take()
            .ok_or(ActionError::NoStopRunQuestion)?;
        match ops::run_cancel(&mut self.client, &ask.run_id) {
            Ok(_) => {}
            Err(ClientError::Refused(error)) => match ask.at {
                StopRunPlace::Result => {
                    self.model.windows.refusal = Some((WindowKind::Result, error.message.clone()));
                }
                StopRunPlace::Commands => {
                    self.model.windows.refusal =
                        Some((WindowKind::Commands, error.message.clone()));
                }
                StopRunPlace::Menu => self.model.effects.push(Effect::Log {
                    line: format!(
                        "stopping run {} was refused with {}",
                        ask.run_id, error.code
                    ),
                }),
            },
            Err(error) => return Err(error.into()),
        }
        self.read_windows()
    }

    /// Lets the question go once its run is no longer one Stop is offered for, or its result
    /// window no longer shows it, after each read.
    pub(super) fn settle_stop_run(&mut self) {
        let windows = &self.model.windows;
        let Some(ask) = windows.stop_run.as_ref() else {
            return;
        };
        let still = match ask.at {
            StopRunPlace::Menu => windows
                .records
                .get(&ask.run_id)
                .and_then(Option::as_ref)
                .is_some_and(offered),
            // A row whose command allows several runs has no Stop, so nothing asks there.
            StopRunPlace::Commands => windows
                .records
                .get(&ask.run_id)
                .and_then(Option::as_ref)
                .is_some_and(|run| {
                    offered_in_row(run)
                        && !super::command_runs::several(&self.model, &run.command.id)
                }),
            StopRunPlace::Result => windows
                .result
                .as_ref()
                .is_some_and(|open| open.run.run.run_id == ask.run_id && offered(&open.run.run)),
        };
        if !still {
            self.model.windows.stop_run = None;
        }
    }
}
