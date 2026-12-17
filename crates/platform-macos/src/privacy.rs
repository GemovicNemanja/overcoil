//! A command's own privacy identity for its runs without approval, as
//! `spec/decisions/0028-give-each-command-its-own-privacy-identity.md` records it.
//!
//! - [`clone_file`] makes the APFS clone of the copy of the bundled Bash that a command's bundle
//!   holds, which shares the copy's blocks and keeps its signature.
//! - [`register`], [`reset`] and [`unregister`] are the steps that remove the privacy records
//!   macOS keeps for a bundle's identifier: `tccutil` names a bundle only once LaunchServices
//!   knows it, so the bundle is registered, its records reset for every service, and registered
//!   no more. [`forget`] runs the three.
//! - [`preflight`] asks the privacy daemon, through the private `TCCAccessPreflight`, what it would
//!   answer the calling process for a service. It raises no dialog and writes no record, and the
//!   daemon judges the process by its responsible process, so a probe program started by a
//!   disclaimed program hears that program's grants.
//!
//! `TCCAccessPreflight` has no header. It is looked up with `dlopen` and `dlsym` once, so a release
//! without it is a value ([`PreflightMissing`]) and the caller reports that it can't tell.

use std::ffi::{CString, c_void};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use core_foundation::base::TCFType;
use core_foundation::string::CFString;

/// LaunchServices' registration tool, the only way to remove a bundle from its database.
pub const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

/// The privacy database's reset tool.
pub const TCCUTIL: &str = "/usr/bin/tccutil";

/// The private framework that exports `TCCAccessPreflight`.
const TCC_FRAMEWORK: &std::ffi::CStr = c"/System/Library/PrivateFrameworks/TCC.framework/TCC";

/// How long one of the system tools may take before it is ended.
const TOOL_BOUND: Duration = Duration::from_secs(10);

/// `CLONE_NOFOLLOW` from `<sys/clonefile.h>`: a link at the source is cloned as a link, never
/// followed.
const CLONE_NOFOLLOW: u32 = 0x0001;

/// `CLONE_NOOWNERCOPY` from `<sys/clonefile.h>`: the clone belongs to the caller, whoever owns the
/// source.
const CLONE_NOOWNERCOPY: u32 = 0x0002;

type Preflight = unsafe extern "C" fn(*const c_void, *const c_void) -> libc::c_int;

/// Makes `to`, which must not exist, an APFS clone of the file `from`: a new file that shares
/// `from`'s blocks until either is written, with its bytes, mode and extended attributes. A
/// volume that can't clone, or a `to` that exists, is the call's error and nothing is made.
#[expect(
    unsafe_code,
    reason = "clonefile is the C library's call for an APFS clone, with no standard library binding"
)]
pub fn clone_file(from: &Path, to: &Path) -> io::Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL byte in the source"))?;
    let to = CString::new(to.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL byte in the target"))?;
    // SAFETY: both paths are valid NUL-terminated strings that outlive the call, which only
    // reads them.
    let cloned = unsafe {
        libc::clonefile(
            from.as_ptr(),
            to.as_ptr(),
            CLONE_NOFOLLOW | CLONE_NOOWNERCOPY,
        )
    };
    if cloned == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Runs one of the system tools with `args`, nothing on its standard streams and no
/// environment, and answers whether it exited 0 within [`TOOL_BOUND`]. A tool past its bound is
/// killed. Both are system programs that run nothing a person's files choose, so they start under
/// the caller's responsibility (decision 0029).
fn tool(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("{program} didn\u{2019}t start: {error}"))?;
    let deadline = Instant::now() + TOOL_BOUND;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("{program} ended with {status}")),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{program} didn\u{2019}t finish within {TOOL_BOUND:?}"
                ));
            }
            Err(error) => return Err(format!("{program} couldn\u{2019}t be waited for: {error}")),
        }
    }
}

/// Registers the bundle at `bundle` with LaunchServices, so `tccutil` can name its identifier.
pub fn register(bundle: &Path) -> Result<(), String> {
    tool(LSREGISTER, &["-f".as_ref(), bundle.as_os_str()])
}

/// Removes the bundle at `bundle` from LaunchServices' database.
pub fn unregister(bundle: &Path) -> Result<(), String> {
    tool(LSREGISTER, &["-u".as_ref(), bundle.as_os_str()])
}

/// Resets every privacy record macOS keeps for the bundle identifier `identifier`. It fails
/// unless LaunchServices knows a bundle with that identifier ([`register`]).
pub fn reset(identifier: &str) -> Result<(), String> {
    tool(
        TCCUTIL,
        &["reset".as_ref(), "All".as_ref(), identifier.as_ref()],
    )
}

/// Removes the privacy records macOS keeps for the bundle at `bundle`, whose identifier is
/// `identifier`: registered, reset and registered no more. The bundle is unregistered even when
/// the reset fails; the first failure is the answer.
pub fn forget(bundle: &Path, identifier: &str) -> Result<(), String> {
    register(bundle)?;
    let reset = reset(identifier);
    let unregistered = unregister(bundle);
    reset.and(unregistered)
}

/// `TCCAccessPreflight` isn't in this macOS release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreflightMissing;

/// The preflight call, looked up once.
#[expect(
    unsafe_code,
    reason = "dlopen and dlsym are the C library's loader, and TCCAccessPreflight has no header to link against"
)]
fn preflight_call() -> Option<Preflight> {
    static FOUND: OnceLock<Option<usize>> = OnceLock::new();
    let address = (*FOUND.get_or_init(|| {
        // SAFETY: the path is a valid NUL-terminated string that outlives the call; a framework
        // that is missing answers null. The handle is never closed, so the symbol stays valid.
        let handle = unsafe { libc::dlopen(TCC_FRAMEWORK.as_ptr(), libc::RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: the handle is the one dlopen just answered, and the name is a valid
        // NUL-terminated string that outlives the call.
        let found = unsafe { libc::dlsym(handle, c"TCCAccessPreflight".as_ptr()) };
        (!found.is_null()).then_some(found as usize)
    }))?;
    // SAFETY: the address is TCC's `TCCAccessPreflight`, whose signature is
    // `int (CFStringRef service, CFDictionaryRef options)`, which `Preflight` spells with both
    // references as raw pointers; it stays valid for the process's life.
    Some(unsafe { std::mem::transmute::<usize, Preflight>(address) })
}

/// What the privacy daemon would answer the calling process, judged by its responsible process,
/// for `service`, a service's full name such as `kTCCServiceSystemPolicyAllFiles`: `0` granted,
/// `1` refused, `2` undecided, as the daemon answers it. It raises no dialog and writes no record.
#[expect(
    unsafe_code,
    reason = "TCCAccessPreflight is reached through the function pointer dlsym found"
)]
pub fn preflight(service: &str) -> Result<i32, PreflightMissing> {
    let call = preflight_call().ok_or(PreflightMissing)?;
    let service = CFString::new(service);
    // SAFETY: the service is a CFString that lives for the call, passed as its reference, and the
    // options are null, which the call takes as none.
    let answer = unsafe { call(service.as_concrete_TypeRef().cast(), std::ptr::null()) };
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clone_has_the_sources_bytes_and_mode_and_never_replaces_a_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("overcoil-privacy-clone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let from = dir.join("from");
        std::fs::write(&from, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&from, std::fs::Permissions::from_mode(0o755)).unwrap();
        let to = dir.join("to");
        clone_file(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"#!/bin/sh\n");
        assert_eq!(
            std::fs::metadata(&to).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(clone_file(&from, &to).is_err(), "an existing target");
        assert!(clone_file(&dir.join("missing"), &dir.join("other")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The privacy and LaunchServices calls on this Mac, which `make test-macos` runs. None
    /// writes, changes or resets a privacy record: a preflight writes none, and `reset` and
    /// `forget` are never called here. A bundle the test builds is registered and unregistered.
    #[cfg(target_os = "macos")]
    mod macos {
        use super::super::*;
        /// Whether LaunchServices' database holds a bundle at `bundle`, read from its dump.
        fn registered(bundle: &Path) -> bool {
            let dump = Command::new(LSREGISTER)
                .arg("-dump")
                .stderr(Stdio::null())
                .output()
                .unwrap();
            let wanted = format!("{} (", bundle.display());
            String::from_utf8_lossy(&dump.stdout).lines().any(|line| {
                line.strip_prefix("path:")
                    .is_some_and(|path| path.trim_start().starts_with(&wanted))
            })
        }

        /// Unregisters the bundle and removes the test's folder however the test ends.
        struct Registered {
            dir: std::path::PathBuf,
            bundle: std::path::PathBuf,
        }

        impl Drop for Registered {
            fn drop(&mut self) {
                let _ = unregister(&self.bundle);
                let _ = std::fs::remove_dir_all(&self.dir);
            }
        }

        #[test]
        #[ignore = "macOS integration test: asks the privacy daemon without a dialog; run with make test-macos"]
        fn this_release_has_the_preflight_call_and_it_answers_a_known_answer() {
            let answer = preflight("kTCCServiceSystemPolicyAllFiles")
                .expect("this macOS release exports TCCAccessPreflight");
            assert!((0..=2).contains(&answer), "{answer}");
        }

        #[test]
        #[ignore = "macOS integration test: registers a bundle the test builds with LaunchServices; run with make test-macos"]
        fn a_bundle_is_registered_and_registered_no_more() {
            let dir = std::env::temp_dir()
                .join(format!("overcoil-privacy-register-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let identifier = format!("dev.overcoil.test.register-{}", std::process::id());
            let bundle = dir.join("Registered.app");
            std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
            std::fs::write(
                bundle.join("Contents/Info.plist"),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>CFBundleIdentifier</key><string>{identifier}</string>\n  <key>CFBundleExecutable</key><string>tool</string>\n  <key>CFBundlePackageType</key><string>APPL</string>\n  <key>LSBackgroundOnly</key><true/>\n</dict>\n</plist>\n"
                ),
            )
            .unwrap();
            std::fs::copy("/usr/bin/true", bundle.join("Contents/MacOS/tool")).unwrap();
            let bundle = std::fs::canonicalize(&bundle).unwrap();
            let registration = Registered {
                dir,
                bundle: bundle.clone(),
            };
            assert!(!registered(&bundle));
            register(&bundle).unwrap();
            assert!(registered(&bundle), "registered");
            unregister(&bundle).unwrap();
            assert!(!registered(&bundle), "registered no more");
            drop(registration);
        }
    }
}
