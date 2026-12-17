//! The LocalAuthentication dialog behind a human-presence assertion (`spec/policy/presence.md`,
//! `ARCHITECTURE.md` section 4.7): biometry first, and the account password when the person chooses
//! the fallback or the device offers no biometry, unless the caller allows biometry alone (the
//! settings file's `presence.allow_password`). The caller binds the method to its challenge
//! and fingerprint; this module only asks the person and says how they authenticated.

use std::fmt;
use std::sync::mpsc;
use std::time::Duration;

use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAError, LAPolicy};

use overcoil_protocol::presence::PresenceMethod;

/// The longest the dialog may stay open before the attempt is treated as cancelled: under the
/// challenge's lifetime, so an answer is never too late for it (`spec/policy/presence.md`).
pub const DIALOG_TIMEOUT: Duration = Duration::from_secs(110);

/// Why no assertion could be obtained, with the `LAError` code where the framework gave one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthenticationError {
    /// The biometric policy failed for a reason that is not a fallback to the password.
    Biometry(i64),
    /// The account-password policy failed after the fallback.
    Password(i64),
}

impl AuthenticationError {
    /// Whether the person or the system cancelled the dialog, or it timed out, rather than
    /// authentication failing.
    pub fn cancelled(&self) -> bool {
        match self {
            Self::Biometry(code) | Self::Password(code) => is_cancellation(*code),
        }
    }
}

impl fmt::Display for AuthenticationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Biometry(code) => write!(f, "biometric authentication failed (LAError {code})"),
            Self::Password(code) => write!(f, "password authentication failed (LAError {code})"),
        }
    }
}

impl std::error::Error for AuthenticationError {}

/// The reason text the dialog shows for a decision: the product and the fingerprint's first
/// twelve digits, so the person can match it to the decision on screen.
pub fn reason_for(decision_fingerprint: &str) -> String {
    let shown = decision_fingerprint
        .get(..12)
        .unwrap_or(decision_fingerprint);
    format!("Overcoil: confirm your presence for decision {shown}")
}

/// Whether a biometric policy's failure leads to the account-password policy rather than to
/// a refusal: the person chose the fallback, or the device has no usable biometry.
pub fn falls_back_to_password(code: i64) -> bool {
    [
        LAError::UserFallback.0,
        LAError::BiometryNotAvailable.0,
        LAError::BiometryNotEnrolled.0,
        LAError::BiometryLockout.0,
    ]
    .iter()
    .any(|c| (*c as i64) == code)
}

/// Whether an `LAError` code ends the dialog without an answer: the person cancelled it, the
/// system or the app did, or the dialog's time passed, which [`authenticate`] reports as the
/// system's cancel.
pub fn is_cancellation(code: i64) -> bool {
    [
        LAError::UserCancel.0,
        LAError::SystemCancel.0,
        LAError::AppCancel.0,
    ]
    .iter()
    .any(|c| (*c as i64) == code)
}

#[expect(
    unsafe_code,
    reason = "LAContext and its reply block are Objective-C calls through objc2"
)]
fn evaluate(
    policy: LAPolicy,
    reason: &NSString,
    timeout: Duration,
    password: bool,
) -> Result<(), i64> {
    // SAFETY: LAContext's initializer has no preconditions and returns a context this function
    // owns.
    let context = unsafe { LAContext::new() };
    if !password {
        // An empty title hides the dialog's password button, which would lead only to an
        // assertion the runtime refuses.
        // SAFETY: the context is live, and the setter copies the string it is given.
        unsafe { context.setLocalizedFallbackTitle(Some(&NSString::from_str(""))) };
    }
    // SAFETY: the context is live for the call, which reports through the error it returns and
    // through no pointer this function passes.
    if let Err(error) = unsafe { context.canEvaluatePolicy_error(policy) } {
        return Err(error.code() as i64);
    }
    let (tx, rx) = mpsc::channel::<(bool, i64)>();
    let block = block2::RcBlock::new(move |success: Bool, error: *mut NSError| {
        let code = if error.is_null() {
            0
        } else {
            // SAFETY: LocalAuthentication passes either null or a live NSError for the
            // duration of the callback, and this one is not null.
            (unsafe { (*error).code() }) as i64
        };
        let _ = tx.send((success.as_bool(), code));
    });
    // SAFETY: the block is sendable, as the method requires: it captures only the channel's
    // sender, which is Send, and the framework may call it on any thread. The framework copies
    // the block, so it lives until the framework calls it on every path, the timeout's included,
    // where its send finds no receiver and is dropped. The context stays alive here until the
    // reply arrives or, at the timeout, until it is invalidated below.
    unsafe { context.evaluatePolicy_localizedReason_reply(policy, reason, &block) };
    await_reply(&rx, timeout, || {
        // The dialog may still be on the screen. Invalidating the context ends the evaluation
        // at once rather than whenever the released context is deallocated; its reply then
        // reaches no one.
        // SAFETY: the context is live and invalidation has no precondition; nothing uses the
        // context after it.
        unsafe { context.invalidate() };
    })
}

/// The answer the reply block sent, or, when none arrives within `timeout`, the system's cancel,
/// after `abandon` has ended the evaluation that never answered.
fn await_reply(
    replies: &mpsc::Receiver<(bool, i64)>,
    timeout: Duration,
    abandon: impl FnOnce(),
) -> Result<(), i64> {
    match replies.recv_timeout(timeout) {
        Ok((true, _)) => Ok(()),
        Ok((false, code)) => Err(code),
        Err(_) => {
            abandon();
            Err(LAError::SystemCancel.0 as i64)
        }
    }
}

/// How long a dialog asked to stay open for `seconds` stays open: at most [`DIALOG_TIMEOUT`].
pub fn dialog_timeout(seconds: u64) -> Duration {
    Duration::from_secs(seconds).min(DIALOG_TIMEOUT)
}

/// Shows the dialog and reports how the person authenticated. This blocks the calling thread
/// until the person answers or the dialog has been open for `seconds`, at most
/// [`DIALOG_TIMEOUT`], the password's fallback included in the same bound, and it is never
/// called from a test that runs unattended.
/// When `password` is false only biometry counts: a failure that would fall back to the account
/// password ends the attempt, since the runtime refuses an assertion made with it.
pub fn authenticate(
    reason: &str,
    seconds: u64,
    password: bool,
) -> Result<PresenceMethod, AuthenticationError> {
    let reason = NSString::from_str(reason);
    let deadline = std::time::Instant::now() + dialog_timeout(seconds);
    let left = || deadline.saturating_duration_since(std::time::Instant::now());
    match evaluate(
        LAPolicy::DeviceOwnerAuthenticationWithBiometrics,
        &reason,
        left(),
        password,
    ) {
        Ok(()) => Ok(PresenceMethod::Biometry),
        Err(code) => match after_biometry(code, password) {
            AfterBiometry::Password => {
                evaluate(LAPolicy::DeviceOwnerAuthentication, &reason, left(), true)
                    .map(|()| PresenceMethod::Password)
                    .map_err(AuthenticationError::Password)
            }
            AfterBiometry::Fail => Err(AuthenticationError::Biometry(code)),
        },
    }
}

/// What follows a biometric policy that failed with an `LAError` code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterBiometry {
    /// The account-password policy is evaluated next.
    Password,
    /// The attempt ends with the biometric failure.
    Fail,
}

/// Whether the account password is asked after biometry failed with `code`: only for a failure
/// that falls back to it, and only while `password` allows it.
pub fn after_biometry(code: i64, password: bool) -> AfterBiometry {
    if password && falls_back_to_password(code) {
        AfterBiometry::Password
    } else {
        AfterBiometry::Fail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dialog closes when its caller says, and never later than 110 seconds.
    #[test]
    fn the_dialog_closes_at_110_seconds_or_sooner() {
        assert_eq!(DIALOG_TIMEOUT, Duration::from_secs(110));
        assert_eq!(dialog_timeout(30), Duration::from_secs(30));
        assert_eq!(dialog_timeout(110), DIALOG_TIMEOUT);
        assert_eq!(dialog_timeout(300), DIALOG_TIMEOUT);
        assert_eq!(dialog_timeout(0), Duration::ZERO);
    }

    #[test]
    fn an_evaluation_without_an_answer_is_abandoned_and_cancelled() {
        // The reply is waiting, so no bound is reached and nothing is abandoned.
        let (tx, rx) = mpsc::channel();
        tx.send((true, 0)).unwrap();
        let mut abandoned = false;
        assert_eq!(
            await_reply(&rx, Duration::ZERO, || abandoned = true),
            Ok(())
        );
        tx.send((false, LAError::UserCancel.0 as i64)).unwrap();
        assert_eq!(
            await_reply(&rx, Duration::ZERO, || abandoned = true),
            Err(LAError::UserCancel.0 as i64)
        );
        assert!(!abandoned);

        // No reply within the bound: the evaluation is abandoned and reported as the system's
        // cancel, which counts as a cancellation.
        let answer = await_reply(&rx, Duration::ZERO, || abandoned = true);
        assert!(abandoned);
        assert_eq!(answer, Err(LAError::SystemCancel.0 as i64));
        assert!(is_cancellation(LAError::SystemCancel.0 as i64));
        drop(tx);
    }

    /// Without the password allowed, no failure of biometry leads to it, so the person's choice
    /// of the fallback or a Mac without usable biometry ends the attempt; with it allowed, only
    /// those failures do.
    #[test]
    fn the_password_follows_biometry_only_when_allowed() {
        let fallbacks = [
            LAError::UserFallback,
            LAError::BiometryNotAvailable,
            LAError::BiometryNotEnrolled,
            LAError::BiometryLockout,
        ];
        for code in fallbacks {
            assert_eq!(after_biometry(code.0 as i64, true), AfterBiometry::Password);
            assert_eq!(after_biometry(code.0 as i64, false), AfterBiometry::Fail);
        }
        for code in [
            LAError::UserCancel,
            LAError::SystemCancel,
            LAError::AuthenticationFailed,
        ] {
            assert_eq!(after_biometry(code.0 as i64, true), AfterBiometry::Fail);
            assert_eq!(after_biometry(code.0 as i64, false), AfterBiometry::Fail);
        }
        // A cancel still reads as one with the password not allowed, so the core treats it as
        // the person's cancel rather than a failure.
        assert!(AuthenticationError::Biometry(LAError::UserCancel.0 as i64).cancelled());
        assert!(!AuthenticationError::Biometry(LAError::UserFallback.0 as i64).cancelled());
    }

    #[test]
    fn the_shape_of_the_adapter_without_a_dialog() {
        assert_eq!(
            reason_for("555e4687526b1cf1e3fa1c328ecee6bcd45ce975719dfeef25c45c2d10a4b81d"),
            "Overcoil: confirm your presence for decision 555e4687526b"
        );
        assert!(falls_back_to_password(LAError::UserFallback.0 as i64));
        assert!(falls_back_to_password(
            LAError::BiometryNotEnrolled.0 as i64
        ));
        assert!(!falls_back_to_password(LAError::UserCancel.0 as i64));
        assert!(!falls_back_to_password(
            LAError::AuthenticationFailed.0 as i64
        ));
        for cancel in [
            LAError::UserCancel,
            LAError::SystemCancel,
            LAError::AppCancel,
        ] {
            assert!(is_cancellation(cancel.0 as i64));
            assert!(AuthenticationError::Biometry(cancel.0 as i64).cancelled());
            assert!(AuthenticationError::Password(cancel.0 as i64).cancelled());
        }
        for failure in [
            LAError::AuthenticationFailed,
            LAError::PasscodeNotSet,
            LAError::UserFallback,
        ] {
            assert!(!is_cancellation(failure.0 as i64));
            assert!(!AuthenticationError::Password(failure.0 as i64).cancelled());
        }
        assert_eq!(
            AuthenticationError::Biometry(-2).to_string(),
            "biometric authentication failed (LAError -2)"
        );
    }
}
