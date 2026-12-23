//! The updater as the app sees it (`spec/scheduling/auto-update.md`, decision 0046): what
//! `update.status` reports, the check the app's opening asks for, the Needs you row and page of
//! its failure and its dismissal, setup's checkbox, and the moment the app starts the update of a
//! staged release and quits. The updater
//! is no command and no run, so nothing here reads the catalogue or a run.

use overcoil_protocol::decisions::{SettingChange, UpdateFailure, UpdateOutcome};

use crate::client::ProtocolClient;

use super::action::Action;
use super::channel::{ApprovalChannel, ChannelError};
use super::error::ActionError;
use super::model::Model;
use super::state::{Effect, SetupCheckView, UpdateFailureView};
use super::{AppCore, strings};

/// The line a failure's row and page show, with "Overcoil tries again tomorrow." after it while
/// the next check can find it changed.
pub(crate) fn failure_line(failure: &UpdateFailure) -> String {
    let version = failure.version.as_deref();
    let (line, again) = match (failure.reason, version) {
        (UpdateOutcome::DiskFull, _) => (strings::UPDATE_DISK_FULL.to_owned(), true),
        (UpdateOutcome::NetworkUnreachable, _) => (strings::UPDATE_NETWORK.to_owned(), true),
        (UpdateOutcome::ReleaseKeyMissing, _) => {
            (strings::UPDATE_RELEASE_KEY_MISSING.to_owned(), false)
        }
        (
            reason @ (UpdateOutcome::InstallFailed | UpdateOutcome::InstallRolledBack),
            Some(version),
        ) => (strings::update_failed_for(reason, version), false),
        (
            reason @ (UpdateOutcome::TagNotSigned
            | UpdateOutcome::TagInconsistent
            | UpdateOutcome::TagMissingHash
            | UpdateOutcome::DownloadFailed
            | UpdateOutcome::HashMismatch
            | UpdateOutcome::StageFailed
            | UpdateOutcome::VerificationFailed
            | UpdateOutcome::TimedOut),
            Some(version),
        ) => (strings::update_failed_for(reason, version), true),
        _ => (strings::UPDATE_SCRIPT_FAILED.to_owned(), true),
    };
    if again {
        format!("{line} {}", strings::UPDATE_TRIES_AGAIN)
    } else {
        line
    }
}

/// The updater's failure while the setting is on: the later of what `update.status` last
/// reported and the staged update this app couldn't start; none otherwise, and none when the
/// person dismissed it or a later one.
pub(crate) fn failure(model: &Model) -> Option<&UpdateFailure> {
    let update = model.update.as_ref().filter(|update| update.auto_update)?;
    let at = |failure: &UpdateFailure| overcoil_protocol::time::parse_time(&failure.at);
    let failure = match (update.failure.as_ref(), model.update_not_started.as_ref()) {
        (Some(reported), Some(local)) if at(reported) > at(local) => Some(reported),
        (reported, local) => local.or(reported),
    }?;
    (!dismissed(model, failure)).then_some(failure)
}

/// Whether the person dismissed `failure`: its check ran no later than the one whose failure
/// they dismissed.
fn dismissed(model: &Model, failure: &UpdateFailure) -> bool {
    let Some(dismissed) = model.update_dismissed.as_deref() else {
        return false;
    };
    let parse = overcoil_protocol::time::parse_time;
    match (parse(&failure.at), parse(dismissed)) {
        (Some(failed), Some(dismissed)) => failed <= dismissed,
        _ => failure.at == dismissed,
    }
}

/// The updater's Needs you row and page words: the title, the reason's short form and its whole
/// line.
pub(crate) fn failure_view(model: &Model) -> Option<UpdateFailureView> {
    let failure = failure(model)?;
    Some(UpdateFailureView {
        title: strings::UPDATE_FAILED_TITLE.to_owned(),
        detail: strings::update_failed_short(failure.reason).to_owned(),
        line: failure_line(failure),
    })
}

/// The page's panel: the installed version and the release the failure names, each as a label
/// and its value; none when the failure names no release.
pub(crate) fn versions(model: &Model) -> Vec<(String, String)> {
    let Some(newest) = failure(model).and_then(|failure| failure.version.clone()) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    if let Some(runtime) = model.runtime.as_ref() {
        rows.push((
            strings::UPDATE_INSTALLED.to_owned(),
            runtime.runtime_version.clone(),
        ));
    }
    rows.push((strings::UPDATE_NEWEST.to_owned(), newest));
    rows
}

/// Setup's "Keep Overcoil up to date", ticked as the setting in force says; none while the
/// runtime doesn't report it.
pub(crate) fn setup_switch(model: &Model) -> Option<SetupCheckView> {
    let update = model.update.as_ref()?;
    Some(SetupCheckView {
        title: strings::SETUP_AUTO_UPDATE_TITLE.to_owned(),
        line: strings::SETUP_AUTO_UPDATE_LINE.to_owned(),
        note: None,
        checked: update.auto_update,
        toggle: Action::ToggleSetupAutoUpdate,
    })
}

/// Whether any Overcoil window is open: the decision window, setup, a result and the Secrets,
/// Schedules, Commands and Connections windows.
pub(crate) fn window_open(model: &Model) -> bool {
    let windows = &model.windows;
    model.decision.open
        || model.setup.is_some()
        || windows.result.is_some()
        || windows.secrets_open
        || windows.schedules_open
        || windows.commands_open
        || windows.connections_open
}

/// The staged bundle to install now: only while the setting is on, the runtime reports nothing
/// running, serving or queued and no run waiting for the person, and no window is open
/// (`spec/scheduling/auto-update.md`, the swap). Once an update started, none again.
pub(crate) fn ready_to_install(model: &Model) -> Option<String> {
    if model.update_started || window_open(model) || !model.pending.is_empty() {
        return None;
    }
    let runtime = model.runtime.as_ref()?;
    if runtime.runs.running + runtime.runs.serving + runtime.runs.queued > 0 {
        return None;
    }
    let update = model.update.as_ref().filter(|update| update.auto_update)?;
    update.staged.as_ref().map(|staged| staged.app.clone())
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Reads `update.status`; a runtime that doesn't serve it reports nothing of the updater.
    pub(crate) fn read_update(&mut self) -> Result<(), ActionError> {
        self.model.update = match self.channel.update_status() {
            Ok(status) => Some(status),
            Err(ChannelError::Refused(error)) if error.code == "unknown_operation" => None,
            Err(error) => return Err(error.into()),
        };
        if let Some(staged_app) = ready_to_install(&self.model) {
            self.model.update_started = true;
            self.model
                .effects
                .push(Effect::InstallUpdate { staged_app });
        }
        Ok(())
    }

    /// The app's opening, at login too: asks the updater for the check it makes as the app opens
    /// (`decision.check_for_update` with `opened`), which the runtime refuses while the setting
    /// reads off, within the minimum gap of the last check and while an install's failure is
    /// kept. The answer changes nothing the app shows: what a check finds reaches the app through
    /// `update.status` on the timer's reads, and a staged release installs as any check's does
    /// ([`ready_to_install`]). A refusal, or a runtime that doesn't serve it or doesn't answer,
    /// leaves the check to the next opening and the daily one.
    pub(crate) fn check_on_open(&mut self) {
        if let Err(error) = self.channel.check_on_open() {
            self.model.effects.push(Effect::Log {
                line: format!("{} {error}", strings::UPDATE_OPEN_CHECK_FAILED),
            });
        }
    }

    /// Setup's checkbox: `auto_update` written off, or on, which waits for Touch ID on its page
    /// once the runtime recorded it off.
    pub(crate) fn toggle_auto_update(&mut self) -> Result<(), ActionError> {
        let on = self
            .model
            .update
            .as_ref()
            .is_some_and(|update| update.auto_update);
        self.channel.set_setting(SettingChange::AutoUpdate(!on))?;
        self.read_update()
    }

    /// The failure page's Done: the failure shown is dismissed, so its row goes until a later
    /// check ends in a failure again, and the window closes.
    pub(crate) fn dismiss_update_failure(&mut self) -> Result<(), ActionError> {
        if let Some(failure) = failure(&self.model) {
            self.model.update_dismissed = Some(failure.at.clone());
        }
        self.close_decisions()
    }

    /// What `bindings::install_update` answered: once the update started, the app quits so the
    /// update can swap the bundles; otherwise it says why on the platform's log, stays, and
    /// shows the staged release in Needs you as the updater's `install_failed` until it opens
    /// again.
    pub(crate) fn update_started(&mut self, started: bool) {
        if started {
            self.model.effects.push(Effect::QuitApp);
            return;
        }
        self.model.effects.push(Effect::Log {
            line: strings::UPDATE_NOT_STARTED.to_owned(),
        });
        let version = self
            .model
            .update
            .as_ref()
            .and_then(|update| update.staged.as_ref())
            .map(|staged| staged.version.clone());
        self.model.update_not_started = Some(UpdateFailure {
            reason: UpdateOutcome::InstallFailed,
            version,
            at: overcoil_protocol::time::to_time(self.config.clock.now()),
        });
    }
}
