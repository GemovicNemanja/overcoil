//! The power assertion that keeps the Mac out of idle sleep while the runtime holds runs, the
//! person's "Keep this Mac awake while something runs" (`spec/policy/decisions.md`, keeping the
//! Mac awake).
//!
//! The assertion is IOKit's `PreventUserIdleSystemSleep`: while it is held, the system does not
//! sleep because the person left the Mac idle. It does nothing else. Closing the lid, choosing
//! Sleep, a low battery or a thermal emergency still sleep the Mac, and the display still sleeps
//! on its own timer. It needs no permission and shows nothing; `pmset -g assertions` lists it
//! under the process's name with the name given here.
//!
//! It also reads the system's power state: asleep, a maintenance wake, which macOS calls a dark
//! wake, or a full wake. In a dark wake the system runs without its display and its sound for its
//! own work, Power Nap's included, for a few seconds, and sleeps again. Nothing the person sees is
//! on, so the scheduler counts it as sleep (`spec/scheduling/missed-runs.md`, events; decisions
//! 0041 and 0042).

use std::ffi::c_void;
use std::fmt;

use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};

/// `kIOPMAssertionTypePreventUserIdleSystemSleep`.
pub const PREVENT_IDLE_SLEEP: &str = "PreventUserIdleSystemSleep";
/// `kIOPMAssertionLevelOn`.
const LEVEL_ON: u32 = 255;
/// `kIOReturnSuccess`.
const SUCCESS: i32 = 0;

/// Why an assertion was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerError {
    /// The `IOReturn` IOKit answered.
    pub status: i32,
}

impl fmt::Display for PowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "IOPMAssertionCreateWithName refused with IOReturn {:#x}",
            self.status
        )
    }
}

impl std::error::Error for PowerError {}

#[expect(
    unsafe_code,
    reason = "IOKit's power-management assertions are a C interface no dependency declares"
)]
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        assertion_type: CFStringRef,
        level: u32,
        name: CFStringRef,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
    fn IOPMAssertionCopyProperties(id: u32) -> *const c_void;
    /// Declared in `IOPMLibPrivate.h` and exported by the IOKit framework the SDK links: the
    /// system's capabilities as powerd last recorded them, as `kIOPMCapability` bits.
    fn IOPMConnectionGetSystemCapabilities() -> u32;
}

/// `kIOPMCapabilityCPU`: the processor runs. Clear, the system is asleep or going to sleep.
pub const CAPABILITY_CPU: u32 = 0x1;
/// `kIOPMCapabilityVideo`: the graphics system is on, which it is in every full wake, whether
/// or not a display is attached or asleep.
pub const CAPABILITY_VIDEO: u32 = 0x2;

/// The notify(3) name powerd posts when the system begins a sleep and when it has woken, to a
/// dark or a full wake, and when a dark wake becomes a full wake: `kIOPMSystemPowerStateNotify`
/// in `IOPMLibPrivate.h`. powerd records the new capabilities in the same turn of its one serial
/// queue, which also answers [`system_capabilities`], so a reading taken after the notification
/// arrives finds them.
pub const POWER_STATE_CHANGED: &std::ffi::CStr = c"com.apple.powermanagement.systempowerstate";

/// The system's power state, as its capabilities describe it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerState {
    /// The processor capability is clear. powerd records this when a sleep begins and keeps it
    /// until it has handled the next wake, so a process that runs as the system wakes, as a
    /// timer that came due in the sleep does, reads it before powerd says which wake it is.
    Asleep,
    /// The processor runs and the graphics system doesn't, as `IOPMIsADarkWake` reads them.
    DarkWake,
    /// The processor and the graphics system both run: the person's wake.
    FullWake,
}

impl PowerState {
    /// The state `capabilities` describe, as `IOPMIsASleep`, `IOPMIsADarkWake` and
    /// `IOPMIsAUserWake` read them.
    pub fn from_capabilities(capabilities: u32) -> Self {
        if capabilities & CAPABILITY_CPU == 0 {
            Self::Asleep
        } else if capabilities & CAPABILITY_VIDEO == 0 {
            Self::DarkWake
        } else {
            Self::FullWake
        }
    }
}

/// The system's capabilities as powerd last recorded them, read fresh on every call, as
/// `kIOPMCapability` bits. IOKit asks powerd over its Mach port, and answers the full wake's
/// bits when powerd can't be reached or refuses, so a failed reading is a full wake. It needs no
/// permission and shows nothing.
#[expect(
    unsafe_code,
    reason = "the IOKit call that reads the system's capabilities"
)]
pub fn system_capabilities() -> u32 {
    // SAFETY: the call takes no arguments, asks powerd for its published state and returns a
    // value.
    unsafe { IOPMConnectionGetSystemCapabilities() }
}

/// The system's power state now.
pub fn power_state() -> PowerState {
    PowerState::from_capabilities(system_capabilities())
}

/// A held `PreventUserIdleSystemSleep` assertion. Dropping it releases the assertion, so the
/// system may idle-sleep again once no other assertion holds it off; the process ending releases
/// it too, since IOKit ties an assertion to the process that created it.
#[derive(Debug)]
pub struct IdleSleepAssertion {
    id: u32,
}

impl IdleSleepAssertion {
    /// Takes the assertion under `name`, the reason `pmset -g assertions` shows.
    #[expect(unsafe_code, reason = "the IOKit call that creates the assertion")]
    pub fn take(name: &str) -> Result<Self, PowerError> {
        let kind = CFString::new(PREVENT_IDLE_SLEEP);
        let name = CFString::new(name);
        let mut id: u32 = 0;
        // SAFETY: both strings are live CFStrings for the whole call, IOKit copies what it keeps
        // of them, and `id` is a valid place for the one u32 it writes.
        let status = unsafe {
            IOPMAssertionCreateWithName(
                kind.as_concrete_TypeRef(),
                LEVEL_ON,
                name.as_concrete_TypeRef(),
                &mut id,
            )
        };
        if status == SUCCESS {
            Ok(Self { id })
        } else {
            Err(PowerError { status })
        }
    }

    /// IOKit's identifier of the assertion.
    pub fn id(&self) -> u32 {
        self.id
    }
}

impl Drop for IdleSleepAssertion {
    #[expect(unsafe_code, reason = "the IOKit call that releases the assertion")]
    fn drop(&mut self) {
        // SAFETY: `id` names an assertion this value created and has not released; it is
        // released once, here. A refusal leaves nothing to undo, so its status is not read.
        unsafe {
            IOPMAssertionRelease(self.id);
        }
    }
}

/// Whether IOKit holds an assertion with this identifier now: its properties can be read. A
/// released assertion has none.
#[expect(
    unsafe_code,
    reason = "the IOKit call that reads an assertion's properties"
)]
pub fn is_held(id: u32) -> bool {
    // SAFETY: the call takes any identifier and answers null for one it doesn't hold; a
    // dictionary it answers is owned by the caller, so it is released once, here.
    unsafe {
        let properties = IOPMAssertionCopyProperties(id);
        if properties.is_null() {
            return false;
        }
        core_foundation::base::CFRelease(properties);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_names_the_status() {
        assert_eq!(
            PowerError {
                status: -536_870_206
            }
            .to_string(),
            "IOPMAssertionCreateWithName refused with IOReturn 0xe00002c2"
        );
    }

    /// The capabilities `pmset -g log` prints for each wake, by its letters: C the processor,
    /// D the disk, N the network, V the graphics, A the sound, P push services; and the bits
    /// powerd records outside them.
    #[test]
    fn the_capabilities_name_the_power_state() {
        let (c, d, n, v, a, p) = (0x1, 0x10, 0x8, 0x2, 0x4, 0x20);
        let (background, silent, early) = (0x40, 0x80, 0x8000);
        // "DarkWake from Deep Idle [CDNP]", as the lid-closed maintenance wakes logged, and a
        // Power Nap wake that allows background work in silence.
        assert_eq!(
            PowerState::from_capabilities(c | d | n | p),
            PowerState::DarkWake
        );
        assert_eq!(
            PowerState::from_capabilities(c | d | n | p | background | silent),
            PowerState::DarkWake
        );
        // "Wake from Deep Idle [CDNVA]" and "DarkWake to FullWake [CDNVAP]".
        assert_eq!(
            PowerState::from_capabilities(c | d | n | v | a),
            PowerState::FullWake
        );
        assert_eq!(
            PowerState::from_capabilities(c | d | n | v | a | p),
            PowerState::FullWake
        );
        // What powerd records when a sleep begins and keeps until it has handled the next
        // wake: no bits. It is sleep, never a full wake.
        assert_eq!(PowerState::from_capabilities(0), PowerState::Asleep);
        // The graphics bit without the processor's describes no wake.
        assert_eq!(PowerState::from_capabilities(v | a), PowerState::Asleep);
        // The early wake notice's flag changes nothing about the state.
        assert_eq!(
            PowerState::from_capabilities(early | c | d | n),
            PowerState::DarkWake
        );
    }

    #[cfg(target_os = "macos")]
    mod macos {
        use super::super::*;

        /// The Mac running the test is in the person's wake, so powerd's reading has the
        /// processor and the graphics system, whether or not a display is attached or asleep;
        /// and it answers at once, with no permission and nothing shown.
        #[test]
        #[ignore = "reads the system's power capabilities: run with make test-macos"]
        fn the_running_mac_reads_a_full_wake() {
            let capabilities = system_capabilities();
            assert_ne!(capabilities & CAPABILITY_CPU, 0, "{capabilities:#x}");
            assert_ne!(capabilities & CAPABILITY_VIDEO, 0, "{capabilities:#x}");
            assert_eq!(power_state(), PowerState::FullWake);
        }

        /// The assertion is held from `take` until it is dropped. It holds off idle sleep only
        /// for the test's own life and shows nothing.
        #[test]
        #[ignore = "takes a real power assertion: run with make test-macos"]
        fn an_assertion_is_held_until_dropped() {
            let assertion = IdleSleepAssertion::take("Overcoil test").unwrap();
            let id = assertion.id();
            assert!(is_held(id));
            drop(assertion);
            assert!(!is_held(id));
        }
    }
}
