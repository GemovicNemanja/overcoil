//! What every surface says of the runtime and a run, derived from the model: whether lockdown
//! stops everything, why the runtime is away, a failed run, a command's name, and the line parts
//! (words and instants) the surfaces' lines are built from.

use overcoil_protocol::ops::{Integrity, RunState};

use super::model::Model;
use super::state::{BackgroundStatus, StatusPart, TimeStyle, Timestamp};
use super::strings;

/// Whether the runtime reports integrity lockdown, when nothing new starts.
pub(crate) fn stopped(model: &Model) -> bool {
    model
        .runtime
        .as_ref()
        .is_some_and(|runtime| runtime.integrity == Integrity::Lockdown)
}

/// What the menu says of a runtime it can't reach.
pub(crate) struct Away {
    pub detail: &'static str,
}

/// Why the runtime is away, from the background item's status the platform last read (decision
/// 0004). Without a status, or one the platform could not name, the menu says only that the
/// runtime can't be reached.
pub(crate) fn away(model: &Model) -> Away {
    match model.background {
        Some(BackgroundStatus::RequiresApproval) => Away {
            detail: strings::ITEM_RUNTIME_DETAIL,
        },
        Some(BackgroundStatus::NotRegistered | BackgroundStatus::NotFound) => Away {
            detail: strings::ITEM_RUNTIME_NOT_REGISTERED_DETAIL,
        },
        Some(BackgroundStatus::Enabled) => Away {
            detail: strings::ITEM_RUNTIME_NOT_RUNNING_DETAIL,
        },
        Some(BackgroundStatus::Unknown) | None => Away {
            detail: strings::ITEM_RUNTIME_UNREACHABLE_DETAIL,
        },
    }
}

pub(crate) fn words(text: impl Into<String>) -> StatusPart {
    StatusPart::Words {
        text: text.into(),
        tone: None,
    }
}

pub(crate) fn time(at: &str, style: TimeStyle) -> StatusPart {
    StatusPart::Time {
        at: Timestamp(at.to_owned()),
        style,
        tone: None,
        on_date: None,
    }
}

pub(crate) fn is_failure(state: RunState) -> bool {
    matches!(
        state,
        RunState::Failed | RunState::TimedOut | RunState::InterruptedUnknown | RunState::Rejected
    )
}

/// The name the command list gives the command with this ID, else the ID.
pub(crate) fn command_name(model: &Model, command_id: &str) -> String {
    model
        .commands
        .iter()
        .find(|entry| entry.core.id.as_deref() == Some(command_id))
        .and_then(|entry| entry.core.name.clone())
        .unwrap_or_else(|| command_id.to_owned())
}
