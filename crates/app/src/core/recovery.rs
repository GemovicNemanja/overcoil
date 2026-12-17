//! The recovery page in lockdown (`spec/design/core-screens.md`, lockdown;
//! `spec/policy/chain.md`, recovery): the cause the runtime reports in `runtime.status`, since
//! when, what the store holds and the two resolutions, derived while the person has it open and
//! the runtime still reports the lockdown.

use overcoil_protocol::decisions::RecoveryResolution;
use overcoil_protocol::ops::{EnrollmentState, ReviewState};

use super::labels;
use super::model::{Model, RecoveryModel, title_of};
use super::presence;
use super::state::{
    RecoveryChoice, RecoveryEntry, RecoveryGroup, RecoveryStage, RecoveryView, TimeStyle, timed,
};
use super::status::command_name;
use super::strings;

pub(crate) fn derive(model: &Model) -> Option<RecoveryView> {
    let recovery = model.recovery.as_ref()?;
    let lockdown = model.runtime.as_ref()?.lockdown.as_ref()?;
    let (cause, cause_detail) = labels::lockdown_cause_text(lockdown.cause);
    let choices = RecoveryResolution::ALL
        .iter()
        .map(|resolution| {
            let (label, detail) = labels::resolution_text(*resolution);
            RecoveryChoice {
                resolution: *resolution,
                label: label.to_owned(),
                detail: strings::recovery_choice_detail(
                    labels::resolution_tag(*resolution),
                    detail,
                ),
                selected: recovery.selected == Some(*resolution),
            }
        })
        .collect();
    let waiting = matches!(
        recovery.stage,
        RecoveryStage::Authenticating | RecoveryStage::Sending
    );
    Some(RecoveryView {
        title: strings::RECOVERY_TITLE.to_owned(),
        intro: strings::recovery_intro(labels::lockdown_because(lockdown.cause)),
        stopped_title: strings::LOCKDOWN_BANNER_TITLE.to_owned(),
        stopped_line: strings::RECOVERY_STOPPED_LINE.to_owned(),
        cause_label: strings::RECOVERY_CAUSE_LABEL.to_owned(),
        cause: cause.to_owned(),
        // "The records don't match the check in your keychain. Observed today at 09:59. The
        // records end somewhere other than where Overcoil last wrote. This is the first failed
        // check; nothing after it is listed."
        found: timed(
            strings::recovery_found_cause(cause),
            lockdown.since.clone(),
            TimeStyle::DayAndClock,
            strings::recovery_found_detail(cause_detail),
        ),
        store_label: strings::RECOVERY_STORE.to_owned(),
        store_summary: strings::RECOVERY_STORE_SUMMARY.to_owned(),
        store: store(model, recovery),
        choices_label: strings::RECOVERY_CHOICES.to_owned(),
        choices,
        choices_note: recovery
            .selected
            .is_none()
            .then(|| strings::RECOVERY_NONE_SELECTED.to_owned()),
        footnote: presence::recovery_footnote(
            recovery.selected.is_some(),
            model.presence.allow_password,
        )
        .to_owned(),
        recover_label: strings::RECOVERY_RECOVER.to_owned(),
        can_recover: recovery.selected.is_some() && !waiting,
        cancel_label: strings::NOT_NOW.to_owned(),
        stage: recovery.stage.clone(),
        presence_area: presence::recovery_area(&recovery.stage, model.presence.allow_password),
    })
}

/// The folders, clients, commands and schedules the store holds, as the runtime lists them to
/// the app (`spec/policy/chain.md`, recovery: the person reviews them before choosing).
fn store(model: &Model, recovery: &RecoveryModel) -> Vec<RecoveryGroup> {
    let line = |parts: &[&str]| parts.join(strings::SOURCE_SEPARATOR);
    let folders = model
        .roots
        .iter()
        .map(|root| RecoveryEntry {
            name: root.name.clone(),
            detail: root.path.clone(),
        })
        .collect();
    let clients = recovery
        .clients
        .iter()
        .filter_map(|client| {
            let state = match client.state {
                EnrollmentState::Enrolled => strings::CLIENT_CONNECTED,
                EnrollmentState::Revoked => strings::CLIENT_DISCONNECTED,
                EnrollmentState::Pending => return None,
            };
            Some(RecoveryEntry {
                name: labels::client_label(&client.name),
                detail: state.to_owned(),
            })
        })
        .collect();
    let commands = model
        .commands
        .iter()
        .filter(|entry| entry.core.review_state != Some(ReviewState::Archived))
        .map(|entry| RecoveryEntry {
            name: title_of(entry),
            detail: line(&[
                &entry.core.root,
                &entry.core.source.path,
                labels::state_of(&entry.core).label(),
            ]),
        })
        .collect();
    let schedules = model
        .schedules
        .iter()
        .map(|schedule| RecoveryEntry {
            name: command_name(model, &schedule.command_id),
            detail: labels::schedule_chip(schedule.state).1.to_owned(),
        })
        .collect();
    [
        (strings::RECOVERY_FOLDERS, folders),
        (strings::RECOVERY_CLIENTS, clients),
        (strings::RECOVERY_COMMANDS, commands),
        (strings::RECOVERY_SCHEDULES, schedules),
    ]
    .into_iter()
    .map(|(label, entries)| RecoveryGroup {
        label: label.to_owned(),
        entries,
        empty: strings::RECOVERY_NONE.to_owned(),
    })
    .collect()
}
