//! The question a copy opened outside the Applications folders asks once a launch
//! (`spec/design/core-screens.md`, moving to Applications): "Move Overcoil to Applications?",
//! with Quit and Move to Applications. Only such a copy asks (`placement::Placement::offers_move`):
//! the installed copy and the repository's build folders never do. Move hands the move to the
//! platform (`Effect::MoveToApplications`, `crate::moving`), and once the copy is in place, or a
//! newer one already is, the app quits so that copy opens; Quit quits, and the next launch from
//! the same place asks again. Nothing here touches the background item or the app's own login
//! item: the moved copy, being installed, does that at its own launch.

use super::state::{Effect, MoveFailure, MoveOutcome, MoveQuestionView, WindowButtonView};
use super::{Action, ActionError, AppCore, ApprovalChannel, ProtocolClient, model::Model, strings};

/// Where the question stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveStage {
    /// Asked, with why the last move didn't happen, if one was tried.
    Asking { problem: Option<MoveFailure> },
    /// The platform is moving the app.
    Moving,
    /// The move is done, or a newer copy was found, and the app is quitting.
    Quitting,
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// At the launch: asks once, from a copy that offers the move.
    pub(super) fn ask_to_move(&mut self) {
        if self.model.placement.offers_move() && self.model.moving.is_none() {
            self.model.moving = Some(MoveStage::Asking { problem: None });
        }
    }

    /// Move to Applications: hands the move to the platform, with both buttons off until it
    /// answers.
    pub(super) fn move_to_applications(&mut self) -> Result<(), ActionError> {
        match self.model.moving {
            Some(MoveStage::Asking { .. }) => {
                self.model.moving = Some(MoveStage::Moving);
                self.model.effects.push(Effect::MoveToApplications);
                Ok(())
            }
            _ => Err(ActionError::NoMoveQuestion),
        }
    }

    /// Quit: quits the app, moving nothing.
    pub(super) fn quit_unmoved(&mut self) -> Result<(), ActionError> {
        match self.model.moving {
            Some(MoveStage::Asking { .. }) => {
                self.model.moving = Some(MoveStage::Quitting);
                self.model.effects.push(Effect::QuitApp);
                Ok(())
            }
            _ => Err(ActionError::NoMoveQuestion),
        }
    }

    /// What the platform's move ended with: the app quits once a copy in the Applications
    /// folder will open, and otherwise asks again with why.
    pub(super) fn move_finished(&mut self, outcome: MoveOutcome) -> Result<(), ActionError> {
        if self.model.moving != Some(MoveStage::Moving) {
            return Err(ActionError::NoMoveQuestion);
        }
        match outcome {
            MoveOutcome::Moved { .. } | MoveOutcome::NewerInstalled { .. } => {
                self.model.moving = Some(MoveStage::Quitting);
                self.model.effects.push(Effect::QuitApp);
            }
            MoveOutcome::Failed { failure } => {
                self.model.moving = Some(MoveStage::Asking {
                    problem: Some(failure),
                });
            }
        }
        Ok(())
    }
}

/// The question, while it asks or the move is under way.
pub(crate) fn question(model: &Model) -> Option<MoveQuestionView> {
    let (problem, busy) = match model.moving.as_ref()? {
        MoveStage::Asking { problem } => (*problem, false),
        MoveStage::Moving | MoveStage::Quitting => (None, true),
    };
    let button = |label: &str, action: Action| WindowButtonView {
        label: label.to_owned(),
        action,
        touch_id: false,
        touch_id_label: None,
        off: busy,
    };
    Some(MoveQuestionView {
        title: strings::MOVE_QUESTION_TITLE.to_owned(),
        message: strings::MOVE_QUESTION_MESSAGE.to_owned(),
        problem: problem.map(|failure| strings::move_failure(failure).to_owned()),
        quit: button(strings::MOVE_QUESTION_QUIT, Action::QuitUnmoved),
        move_app: button(strings::MOVE_QUESTION_MOVE, Action::MoveToApplications),
    })
}
