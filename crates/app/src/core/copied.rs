//! A copy control's feedback: after a press puts text on the pasteboard, the control it was made
//! on says "Copied" for `SHOWS_MS` by the core's clock, then reads as before. A text button and a
//! menu row take "Copied" as their label and a check for their copy glyph; an icon button takes
//! the check and shows "Copied" as its tooltip. Which control shows it, and until when, is the
//! core's: the shell draws the view and answers `Effect::EndCopiedAfter` with
//! `Action::CopiedEnded` once the time has passed, which reads the snapshot again.

use crate::client::ProtocolClient;

use super::channel::ApprovalChannel;
use super::error::ActionError;
use super::model::Model;
use super::state::Effect;
use super::{AppCore, strings};

/// How long a control says "Copied" after its press, in milliseconds.
pub(crate) const SHOWS_MS: i64 = 2000;

/// A control that copies, by the surface it is drawn on and what it copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CopiedControl {
    /// The result window's Copy details, on the run it shows.
    ResultDetails { run_id: String },
    /// Copy link on one of a result's link buttons.
    ResultLink { run_id: String, url: String },
    /// "Copy fix prompt" in Fix with's menu on a failed run's result.
    FixPrompt { run_id: String },
    /// "Copy fix prompt" in Fix with's menu on the settings file's problems.
    SettingsFixPrompt,
    /// Copy path on Raycast's folder, in the Connections window or on setup's connect step.
    RaycastFolder(RaycastFolderPlace),
}

/// Where Raycast's folder, and its Copy path, is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RaycastFolderPlace {
    Connections,
    Setup,
}

/// The last copy a control made, and the instant of its successful write by the core's clock.
#[derive(Debug, Clone)]
pub(crate) struct Copied {
    pub control: CopiedControl,
    pub at: i64,
}

/// Whether `control` says "Copied" in the snapshot derived at `model.now`.
pub(crate) fn shows(model: &Model, control: &CopiedControl) -> bool {
    model
        .copied
        .as_ref()
        .is_some_and(|copied| copied.control == *control && model.now < copied.at + SHOWS_MS)
}

/// A copy control's label: "Copied" while it shows, `label` otherwise.
pub(crate) fn label(model: &Model, control: &CopiedControl, label: &str) -> String {
    if shows(model, control) {
        strings::COPIED.to_owned()
    } else {
        label.to_owned()
    }
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// A new press retires the previous check immediately. The shell reports acceptance
    /// separately because macOS can refuse a pasteboard write.
    pub(super) fn copy_from(&mut self, control: CopiedControl, text: String) {
        self.model.copied = None;
        self.model.copy_request = self.model.copy_request.wrapping_add(1);
        self.model.copying = Some(control);
        self.model.effects.push(Effect::CopyText {
            text,
            request: Some(self.model.copy_request),
        });
    }

    pub(super) fn copy_finished(&mut self, request: u64, written: bool) {
        if request != self.model.copy_request {
            return;
        }
        let Some(control) = self.model.copying.take() else {
            return;
        };
        if !written {
            return;
        }
        match &control {
            CopiedControl::FixPrompt { run_id } => {
                let Some(open) = self.model.windows.result.as_mut() else {
                    return;
                };
                if open.run.run.run_id != *run_id
                    || open.fix_handing.is_some()
                    || open.fix_done.is_some()
                {
                    return;
                }
                open.fix_done = Some(strings::FIX_WITH_COPIED.to_owned());
            }
            CopiedControl::SettingsFixPrompt => {
                let page = &mut self.model.decision;
                if page.settings_fix_handing.is_some() || page.settings_fix_done.is_some() {
                    return;
                }
                page.settings_fix_done = Some(strings::FIX_WITH_COPIED.to_owned());
            }
            _ => {}
        }
        self.model.copied = Some(Copied {
            control,
            at: self.config.clock.now(),
        });
        self.model.effects.push(Effect::EndCopiedAfter {
            ms: SHOWS_MS.unsigned_abs(),
        });
    }

    /// The shell's answer to `Effect::EndCopiedAfter`: a copy whose time has passed is
    /// forgotten, so its control reads as before. A later copy, still showing, stays; its own
    /// answer ends it.
    pub(super) fn copied_ended(&mut self) -> Result<(), ActionError> {
        let now = self.config.clock.now();
        if self
            .model
            .copied
            .as_ref()
            .is_some_and(|copied| now >= copied.at + SHOWS_MS)
        {
            self.model.copied = None;
        }
        Ok(())
    }
}
