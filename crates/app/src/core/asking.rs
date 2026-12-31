//! The least time "Asking" shows once the person asked for the helper's notifications, from the
//! menu's notifications row or setup's permissions step: macOS can answer within milliseconds,
//! and a row that changed at once, or came back as it was, would look as if the press did nothing.
//! It is how the row reads and nothing else: the request is sent at once, what the runtime reports
//! is kept as it comes, and everything but the two rows and the menu's count of its own shows it
//! at once. The shell answers `Effect::EndAskingAfter` with `Action::AskingEnded` once the time
//! has passed.

use overcoil_protocol::ops::{Notifications, NotificationsRead};

use crate::client::ProtocolClient;

use super::AppCore;
use super::channel::ApprovalChannel;
use super::error::ActionError;
use super::model::Model;
use super::state::Effect;

/// How long "Asking" shows at least, in milliseconds.
pub(crate) const SHOWS_MS: i64 = 1000;

/// Whether "Asking" shows at `now` for a press whose snapshot was made at `asked_at`. A clock set
/// back ends it instead of keeping it.
fn holds(asked_at: Option<i64>, now: i64) -> bool {
    asked_at.is_some_and(|at| (at..at.saturating_add(SHOWS_MS)).contains(&now))
}

/// Where the rows say the helper's notifications stand in the snapshot derived at `model.now`:
/// asking for [`SHOWS_MS`] after a press, and otherwise what the runtime reports. None while no
/// runtime answers.
pub(crate) fn shown(model: &Model) -> Option<Notifications> {
    let runtime = model.runtime.as_ref()?;
    Some(if holds(model.notifications_asked_at, model.now) {
        Notifications::Asking
    } else {
        runtime.notifications
    })
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Asks for the helper's notifications, from the menu's row or setup's step. A press while
    /// "Asking" still shows for the one before does nothing.
    pub(super) fn request_notifications(&mut self) -> Result<(), ActionError> {
        if holds(self.model.notifications_asked_at, self.config.clock.now()) {
            return Ok(());
        }
        self.model.now = self.config.clock.now();
        if super::windows::notifications_row(&self.model).is_none() {
            self.agents_open()?;
        }
        self.follow_notifications();
        let outcome = self.ask_notifications();
        // Counted from the answer, since the row says "Asking" from the snapshot that follows it,
        // and whatever the answer was: a runtime that went away meanwhile leaves no row, and the
        // next one's is shown once the time has passed.
        self.model.notifications_asked_at = Some(self.config.clock.now());
        self.model.effects.push(Effect::EndAskingAfter {
            ms: SHOWS_MS.unsigned_abs(),
        });
        outcome
    }

    fn ask_notifications(&mut self) -> Result<(), ActionError> {
        let answer = self.channel.request_notifications()?;
        if let Some(runtime) = self.model.runtime.as_mut() {
            runtime.notifications = answer;
        }
        self.refresh()
    }

    /// The shell's answer to `Effect::EndAskingAfter`: once the time has passed, the settings are
    /// read again where a row shows them, so it says where they stand now. A runtime that doesn't
    /// answer is the timer's to reach.
    pub(super) fn asking_ended(&mut self) -> Result<(), ActionError> {
        self.model.now = self.config.clock.now();
        if holds(self.model.notifications_asked_at, self.model.now) {
            return Ok(());
        }
        self.model.notifications_asked_at = None;
        if self.model.runtime.is_some() && self.notifications_read() == NotificationsRead::Read {
            self.refresh_status(NotificationsRead::Read)?;
        }
        Ok(())
    }
}
