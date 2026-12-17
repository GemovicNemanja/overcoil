//! The Touch ID area of a page whose decision asks for presence (`spec/design/visual-system.md`,
//! the Touch ID area), derived from the decision's stage.

use overcoil_protocol::presence::PresenceChallenge;

use super::state::{ApprovalStage, FailureCause, PresenceArea, PresenceStatus, RecoveryStage};
use super::strings;

/// The longest the Touch ID dialog stays open, 10 seconds under the challenge's lifetime of 120
/// (`spec/policy/presence.md`, the dialog, the challenge and the confirmation).
pub const DIALOG_SECONDS: u64 = 110;

/// How long the dialog for `challenge` may stay open from `now_ms`: [`DIALOG_SECONDS`], or the
/// whole seconds left before the challenge expires when that is sooner, so an answer given while
/// the dialog is open never reaches the runtime after its challenge. A challenge whose expiry
/// can't be read gets the longest.
pub(crate) fn dialog_seconds(challenge: &PresenceChallenge, now_ms: i64) -> u64 {
    let Some(expires_ms) = overcoil_protocol::time::parse_time(&challenge.expires_at) else {
        return DIALOG_SECONDS;
    };
    let left = u64::try_from(expires_ms.saturating_sub(now_ms) / 1000).unwrap_or(0);
    left.min(DIALOG_SECONDS)
}

/// The Touch ID area of a page that decides, from its stage; `password` says whether the
/// account password may stand in for Touch ID, so the area names it only then.
pub(crate) fn approval_area(stage: &ApprovalStage, password: bool) -> PresenceArea {
    area(
        password,
        match stage {
            ApprovalStage::Deciding => PresenceStatus::Ready,
            ApprovalStage::Authenticating => PresenceStatus::Waiting,
            ApprovalStage::Sending => PresenceStatus::Sending,
            ApprovalStage::Failed { cause, message } => ended(*cause, message),
        },
    )
}

/// The area of the recovery page.
pub(crate) fn recovery_area(stage: &RecoveryStage, password: bool) -> PresenceArea {
    area(
        password,
        match stage {
            RecoveryStage::Choosing => PresenceStatus::Ready,
            RecoveryStage::Authenticating => PresenceStatus::Waiting,
            RecoveryStage::Sending => PresenceStatus::Sending,
            RecoveryStage::Failed { cause, message } => ended(*cause, message),
        },
    )
}

/// What a page that asks for presence says under its choices: macOS's dialog, naming the
/// password only while it may stand in for Touch ID.
pub(crate) fn footnote(password: bool) -> &'static str {
    if password {
        strings::PRESENCE_FOOTNOTE
    } else {
        strings::PRESENCE_FOOTNOTE_TOUCH_ID
    }
}

/// What the recovery page says under Recover, before a choice and after one, naming the
/// password only while it may stand in for Touch ID.
pub(crate) fn recovery_footnote(chosen: bool, password: bool) -> &'static str {
    match (chosen, password) {
        (true, true) => strings::RECOVERY_ASKS,
        (true, false) => strings::RECOVERY_ASKS_TOUCH_ID,
        (false, true) => strings::RECOVERY_SELECT_FIRST,
        (false, false) => strings::RECOVERY_SELECT_FIRST_TOUCH_ID,
    }
}

fn area(password: bool, status: PresenceStatus) -> PresenceArea {
    PresenceArea {
        status,
        waiting_title: strings::PRESENCE_WAITING.to_owned(),
        waiting_detail: if password {
            strings::PRESENCE_WAITING_DETAIL
        } else {
            strings::PRESENCE_WAITING_DETAIL_TOUCH_ID
        }
        .to_owned(),
    }
}

/// A failed dialog is the area's failed state; a refusal, or no challenge to answer, is its
/// refused state, with the refusal's sentence.
fn ended(cause: FailureCause, message: &str) -> PresenceStatus {
    let message = message.to_owned();
    match cause {
        FailureCause::PresenceFailed => PresenceStatus::Failed { message },
        FailureCause::Refused | FailureCause::NoChallenge => PresenceStatus::Refused { message },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cause_alone_decides_failed_or_refused() {
        // The same sentence under each cause: the message is never read.
        let message = strings::PRESENCE_FAILED.to_owned();
        for (cause, failed) in [
            (FailureCause::PresenceFailed, true),
            (FailureCause::Refused, false),
            (FailureCause::NoChallenge, false),
        ] {
            let expected = if failed {
                PresenceStatus::Failed {
                    message: message.clone(),
                }
            } else {
                PresenceStatus::Refused {
                    message: message.clone(),
                }
            };
            let approval = ApprovalStage::Failed {
                cause,
                message: message.clone(),
            };
            let recovery = RecoveryStage::Failed {
                cause,
                message: message.clone(),
            };
            assert_eq!(approval_area(&approval, true).status, expected, "{cause:?}");
            assert_eq!(recovery_area(&recovery, true).status, expected, "{cause:?}");
        }
    }

    fn challenge(expires_at: &str) -> PresenceChallenge {
        PresenceChallenge {
            presence_assertion: 1,
            challenge: "c".to_owned(),
            decision_fingerprint: "0".repeat(64),
            issued_at: "2026-09-15T08:00:00.000Z".to_owned(),
            expires_at: expires_at.to_owned(),
        }
    }

    /// A fresh challenge of 120 seconds gets a dialog of 110; one that expires sooner gets the
    /// whole seconds it has left, and an expired one none.
    #[test]
    fn the_dialog_closes_before_its_challenge() {
        let issued = overcoil_protocol::time::parse_time("2026-09-15T08:00:00.000Z").unwrap();
        let fresh = challenge("2026-09-15T08:02:00.000Z");
        assert_eq!(dialog_seconds(&fresh, issued), DIALOG_SECONDS);
        assert_eq!(dialog_seconds(&fresh, issued + 30_500), 89);
        assert_eq!(dialog_seconds(&fresh, issued + 120_000), 0);
        assert_eq!(dialog_seconds(&fresh, issued + 200_000), 0);
        assert_eq!(
            dialog_seconds(&challenge("not a time"), issued),
            DIALOG_SECONDS
        );
    }
}
