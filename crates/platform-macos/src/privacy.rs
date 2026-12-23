//! A command's own privacy identity for its runs without approval, as
//! `spec/decisions/0028-give-each-command-its-own-privacy-identity.md` records it.
//!
//! - [`sign_bundle`] signs a command's bundle as a whole, ad hoc, so its signature seals its
//!   `Info.plist` and its program together
//!   (`spec/decisions/0065-sign-each-commands-bundle-ad-hoc.md`).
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

use std::ffi::{OsStr, c_void};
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

/// Apple's signing tool, part of macOS itself rather than of its developer tools.
pub const CODESIGN: &str = "/usr/bin/codesign";

/// What [`sign_bundle`] gives `codesign` as its environment. `codesign` lays a signature out
/// itself; a release whose `codesign` started the helper this variable replaces would find
/// `/usr/bin/codesign_allocate`, a stand-in that offers to install the developer tools in a dialog
/// on a Mac without them. With a program that is no such helper, signing there fails instead.
const CODESIGN_ENVIRONMENT: [(&str, &str); 1] = [("CODESIGN_ALLOCATE", "/usr/bin/false")];

/// The private framework that exports `TCCAccessPreflight`.
const TCC_FRAMEWORK: &std::ffi::CStr = c"/System/Library/PrivateFrameworks/TCC.framework/TCC";

/// How long one of the system tools may take before it is ended.
const TOOL_BOUND: Duration = Duration::from_secs(10);

type Preflight = unsafe extern "C" fn(*const c_void, *const c_void) -> libc::c_int;

/// Runs one of the system tools with `args`, nothing on its standard streams and only `env` as
/// its environment, and answers whether it exited 0 within [`TOOL_BOUND`]. A tool past its bound
/// is killed. All are system programs that run nothing a person's files choose, so they start under
/// the caller's responsibility (decision 0029).
fn tool(program: &str, args: &[&OsStr], env: &[(&str, &str)]) -> Result<(), String> {
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .envs(env.iter().copied())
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

/// Signs the bundle at `bundle` as a whole under `identifier`, in place of any signature its
/// program carries: ad hoc, so with no key, no keychain and no prompt, with the hardened runtime
/// and no timestamp, so the same bytes and identifier give the same code directory hash. It starts
/// nothing in the bundle.
pub fn sign_bundle(bundle: &Path, identifier: &str) -> Result<(), String> {
    tool(
        CODESIGN,
        &[
            "--sign".as_ref(),
            "-".as_ref(),
            "--force".as_ref(),
            "--options".as_ref(),
            "runtime".as_ref(),
            "--identifier".as_ref(),
            identifier.as_ref(),
            "--timestamp=none".as_ref(),
            bundle.as_os_str(),
        ],
        &CODESIGN_ENVIRONMENT,
    )
}

/// Registers the bundle at `bundle` with LaunchServices, so `tccutil` can name its identifier.
pub fn register(bundle: &Path) -> Result<(), String> {
    tool(LSREGISTER, &["-f".as_ref(), bundle.as_os_str()], &[])
}

/// Removes the bundle at `bundle` from LaunchServices' database.
pub fn unregister(bundle: &Path) -> Result<(), String> {
    tool(LSREGISTER, &["-u".as_ref(), bundle.as_os_str()], &[])
}

/// Resets every privacy record macOS keeps for the bundle identifier `identifier`. It fails
/// unless LaunchServices knows a bundle with that identifier ([`register`]).
pub fn reset(identifier: &str) -> Result<(), String> {
    tool(
        TCCUTIL,
        &["reset".as_ref(), "All".as_ref(), identifier.as_ref()],
        &[],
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

        /// A signed bundle's seal covers all of it, and the same bytes give the same hash. Nothing
        /// here starts the bundle: macOS shows a dialog for one it judges damaged.
        #[test]
        #[ignore = "macOS integration test: signs a bundle the test builds, ad hoc, and never starts it; run with make test-macos"]
        fn a_bundle_signed_ad_hoc_is_sealed_as_a_whole_and_signs_to_the_same_hash() {
            use crate::peer::{file_code, verified_code};
            let dir =
                std::env::temp_dir().join(format!("overcoil-privacy-sign-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let identifier = "dev.overcoil.test.signed";
            let build = |name: &str, shown: &str| {
                let bundle = dir.join(name);
                std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
                std::fs::write(
                    bundle.join("Contents/Info.plist"),
                    format!(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n  <key>CFBundleIdentifier</key><string>{identifier}</string>\n  <key>CFBundleExecutable</key><string>bash</string>\n  <key>CFBundleName</key><string>{shown}</string>\n  <key>CFBundlePackageType</key><string>APPL</string>\n</dict>\n</plist>\n"
                    ),
                )
                .unwrap();
                std::fs::write(
                    bundle.join("Contents/MacOS/bash"),
                    std::fs::read("/bin/bash").unwrap(),
                )
                .unwrap();
                bundle
            };
            let first = build("First.app", "one");
            assert!(
                verified_code(&first).is_err(),
                "a program's own signature seals no Info.plist"
            );
            sign_bundle(&first, identifier).unwrap();
            let signed = verified_code(&first).unwrap();
            assert_eq!(signed.signing.identifier.as_deref(), Some(identifier));
            assert_eq!(signed.signing.team, None);
            assert!(signed.code_directory_hash.is_some());
            assert_eq!(file_code(&first).unwrap(), signed);

            // The same bytes at another path, and the first signed again, give the same hash;
            // another Info.plist gives another.
            let second = build("Second.app", "one");
            sign_bundle(&second, identifier).unwrap();
            assert_eq!(verified_code(&second).unwrap(), signed);
            sign_bundle(&first, identifier).unwrap();
            assert_eq!(verified_code(&first).unwrap(), signed);
            let renamed = build("Renamed.app", "two");
            sign_bundle(&renamed, identifier).unwrap();
            assert_ne!(
                verified_code(&renamed).unwrap().code_directory_hash,
                signed.code_directory_hash
            );

            // Whatever changes in the bundle breaks its seal, though its hash still reads the same.
            let plist = renamed.join("Contents/Info.plist");
            let kept = std::fs::read(&plist).unwrap();
            std::fs::write(&plist, [kept.as_slice(), b"\n"].concat()).unwrap();
            assert!(verified_code(&renamed).is_err(), "a changed Info.plist");
            std::fs::write(&plist, &kept).unwrap();
            assert!(verified_code(&renamed).is_ok());
            std::fs::write(first.join("Contents/added"), b"added").unwrap();
            assert!(verified_code(&first).is_err(), "an added file");
            let program = second.join("Contents/MacOS/bash");
            let mut bytes = std::fs::read(&program).unwrap();
            // Inside the text of every architecture's slice, wherever this release lays them out.
            for at in (0..bytes.len() / 2).step_by(64 * 1024).skip(1) {
                bytes[at] ^= 0xff;
            }
            std::fs::write(&program, &bytes).unwrap();
            assert!(verified_code(&second).is_err(), "a changed program");

            assert!(sign_bundle(&dir.join("Missing.app"), identifier).is_err());
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}
