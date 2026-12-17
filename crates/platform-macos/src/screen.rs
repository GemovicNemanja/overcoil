//! Whether the login session's screen is locked, which the runtime reads for the settings file's
//! `confirmations.drop_on_screen_lock` (`spec/policy/decisions.md`, when a confirmation ends
//! without an answer).
//!
//! CoreGraphics' session dictionary holds `CGSSessionScreenIsLocked` true while the lock screen
//! is up. Reading it needs no permission and shows nothing. A process with no window-server
//! session gets no dictionary, which reads as unlocked: nothing then tells a locked screen apart,
//! and a confirmation still ends at its lifetime.

use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::CFString;

/// The session dictionary's key that is true while the screen is locked.
pub const SCREEN_IS_LOCKED: &str = "CGSSessionScreenIsLocked";

#[expect(
    unsafe_code,
    reason = "CoreGraphics' session dictionary is a C interface no dependency declares"
)]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
}

/// Whether the screen of the login session this process runs in is locked now.
#[expect(
    unsafe_code,
    reason = "the CoreGraphics call that copies the session dictionary"
)]
pub fn locked() -> bool {
    // SAFETY: the call takes no arguments and answers a dictionary the caller owns, or null.
    let raw = unsafe { CGSessionCopyCurrentDictionary() };
    if raw.is_null() {
        return false;
    }
    // SAFETY: `raw` is a non-null dictionary from a Copy function, so this process holds the one
    // reference the create rule hands over, which the wrapper releases when dropped.
    let session: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_create_rule(raw) };
    reads_locked(&session)
}

/// Whether a session dictionary says the screen is locked: its key holds the boolean true.
fn reads_locked(session: &CFDictionary<CFString, CFType>) -> bool {
    let key = CFString::from_static_string(SCREEN_IS_LOCKED);
    session
        .find(&key)
        .and_then(|value| value.downcast::<CFBoolean>())
        .is_some_and(bool::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(pairs: &[(&'static str, CFType)]) -> CFDictionary<CFString, CFType> {
        let pairs: Vec<(CFString, CFType)> = pairs
            .iter()
            .map(|(key, value)| (CFString::from_static_string(key), value.clone()))
            .collect();
        CFDictionary::from_CFType_pairs(&pairs)
    }

    #[test]
    fn only_the_lock_key_holding_true_reads_locked() {
        let yes = CFBoolean::true_value().as_CFType();
        let no = CFBoolean::false_value().as_CFType();
        assert!(reads_locked(&session(&[(SCREEN_IS_LOCKED, yes.clone())])));
        assert!(!reads_locked(&session(&[(SCREEN_IS_LOCKED, no)])));
        assert!(!reads_locked(&session(&[("kCGSSessionOnConsoleKey", yes)])));
        assert!(!reads_locked(&session(&[(
            SCREEN_IS_LOCKED,
            CFString::from_static_string("1").as_CFType(),
        )])));
    }
}
