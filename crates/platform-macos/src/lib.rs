//! The macOS platform adapter: the mechanisms `spec/decisions/` records for this platform,
//! behind the traits the portable crates define.
//!
//! - `peer`: the approval endpoint's peer check, from the audit token the kernel keeps for a
//!   connection, against the requirement of
//!   `spec/decisions/0005-verify-approval-peers-from-the-audit-token.md`.
//! - `keychain`: generic-password items read and written with user interaction disallowed, for
//!   the chain key and head of `spec/policy/chain.md` and the secret slots, every item of a
//!   service deleted for the uninstall's `--remove-data`, and a disposable keychain file for
//!   tests.
//! - `presence`: the LocalAuthentication dialog that produces a human-presence assertion's
//!   method, biometry first and the account password on fallback (`spec/policy/presence.md`).
//! - `process`: the calling process's user ID and login home, from the C library, and its main
//!   bundle's path and identifier, from Foundation.
//! - `access`: the Full Disk Access probe, one byte of the system privacy database, and the
//!   notification the privacy daemon posts when a record changes, as
//!   `spec/decisions/0008-probe-full-disk-access-before-dispatch.md` records them.
//! - `notify`: the runtime helper's notifications and the click that opens the app at an item,
//!   as `spec/decisions/0009-post-from-the-helper-and-open-items-by-url.md` records them, with
//!   the `notifications` feature, which only the runtime enables.
//! - `fsevents`: the FSEvents stream over the registered roots, whose events the runtime turns
//!   into catalogue reconciliation (`ARCHITECTURE.md` §8.1), with the `fsevents` feature, which only the
//!   runtime enables.
//! - `background`: the runtime helper's `SMAppService` login item, its status and its start
//!   after a clean exit, as `spec/decisions/0004-register-the-helper-with-smappservice.md`
//!   records them, with the `background` feature, which only the app enables.
//! - `spawn`: a run without approval started with `posix_spawn` and its responsibility
//!   disclaimed, so the privacy checks judge it as itself, and the call that names a process's
//!   responsible process, as
//!   `spec/decisions/0025-start-runs-without-approval-disclaimed-from-outside-the-bundle.md`
//!   records them.
//! - `privacy`: a command's own privacy identity for its runs without approval: the ad-hoc
//!   signature of its bundle, as `spec/decisions/0065-sign-each-commands-bundle-ad-hoc.md`
//!   records it, the LaunchServices and `tccutil` steps that remove the privacy records
//!   macOS keeps for the bundle, and `TCCAccessPreflight`, which asks without a dialog what the
//!   daemon would answer, as
//!   `spec/decisions/0028-give-each-command-its-own-privacy-identity.md` records them.
//! - `power`: the IOKit assertion that holds off idle sleep while the runtime holds runs and the
//!   person turned on "Keep this Mac awake while something runs", and whether the Mac is in a
//!   dark wake, which the scheduler counts as sleep, with the notification powerd posts when that
//!   changes, as `spec/decisions/0041-count-a-dark-wake-as-sleep.md` records them, with the
//!   `power` feature, which only the runtime enables.
//! - `exchange`: two files exchanged in one step, and one given the access of another, for
//!   replacing an agent host's configuration (`spec/storage/host-cleanup.md`).
//! - `release`: the check of a release bundle before it replaces the installed one, which runs
//!   `scripts/bundle-checks.sh`'s `verify_release_bundle` from the installed bundle's sealed copy,
//!   as `spec/decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md` records it.
//! - `screen`: whether the login session's screen is locked, which the runtime reads for the
//!   settings file's `confirmations.drop_on_screen_lock`.
//! - `termination`: the runtime helper marked as a process that must not be ended suddenly, so
//!   loginwindow sends it a quit event at logout instead of `SIGKILL`, and the application
//!   delegate that turns a quit that ends the session into the runtime's stop and refuses any
//!   other (`ARCHITECTURE.md` §5.6), with the `notifications` feature, which only the runtime enables.
//!
//! - `handlers`: what Launch Services opens a content type or a link scheme with, and where an
//!   application is installed, read for Fix with (`spec/policy/fix-handoff.md`), with the
//!   `handlers` feature, which only the app enables.
//!
//! On any other platform the crate holds only [`NotMacos`], so a portable crate that needs a
//! mechanism gets a typed error rather than a build that pretends.
#![cfg_attr(not(target_os = "macos"), forbid(unsafe_code))]

use std::fmt;

#[cfg(target_os = "macos")]
pub mod access;
#[cfg(all(target_os = "macos", feature = "background"))]
pub mod background;
#[cfg(target_os = "macos")]
pub mod exchange;
#[cfg(all(target_os = "macos", feature = "fsevents"))]
pub mod fsevents;
#[cfg(all(target_os = "macos", feature = "handlers"))]
pub mod handlers;
#[cfg(target_os = "macos")]
pub mod keychain;
#[cfg(all(target_os = "macos", feature = "notifications"))]
pub mod notify;
#[cfg(target_os = "macos")]
pub mod peer;
#[cfg(all(target_os = "macos", feature = "power"))]
pub mod power;
#[cfg(target_os = "macos")]
pub mod presence;
#[cfg(target_os = "macos")]
pub mod privacy;
#[cfg(target_os = "macos")]
pub mod process;
#[cfg(target_os = "macos")]
pub mod release;
#[cfg(target_os = "macos")]
pub mod screen;
#[cfg(target_os = "macos")]
pub mod spawn;
#[cfg(all(target_os = "macos", feature = "notifications"))]
pub mod termination;

/// The error every mechanism here reports where the platform is not macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NotMacos;

impl fmt::Display for NotMacos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("this mechanism exists only on macOS")
    }
}

impl std::error::Error for NotMacos {}

/// Whether the mechanisms here are available on this build's platform.
pub const AVAILABLE: bool = cfg!(target_os = "macos");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stub_names_the_platform() {
        assert_eq!(NotMacos.to_string(), "this mechanism exists only on macOS");
        assert_eq!(AVAILABLE, cfg!(target_os = "macos"));
    }
}
