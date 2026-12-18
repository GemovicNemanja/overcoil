//! Moving a copy opened outside the Applications folders into one, for the core's
//! `MoveToApplications` effect, which the person's Move to Applications asks for
//! (`spec/design/core-screens.md`, moving to Applications; `spec/storage/layout.md`, installing).
//!
//! - **Where.** An Overcoil already at `/Applications/Overcoil.app` or
//!   `~/Applications/Overcoil.app` is the one this copy replaces or gives way to, so the Mac
//!   never holds two installed copies. Without one, `/Applications` when the person can write to
//!   it, and `~/Applications` otherwise, made when missing.
//! - **A copy already there.** A newer one, by `CFBundleShortVersionString` and then
//!   `CFBundleVersion`, is never replaced: it opens instead, and this copy stays where it is. An
//!   older one, or the same version, is replaced, since the person's Move to Applications is the
//!   answer to the question, which names no version; it goes to the Trash, so nothing is lost.
//!   An installed copy that is open is left alone, and the person is asked to quit it first.
//! - **The copy.** `ditto` copies the bundle beside the destination under a hidden name, keeping
//!   its signature, its extended attributes and the download quarantine attribute with them; the
//!   copy then takes the destination's name by a rename, so the destination never holds half a
//!   bundle.
//! - **The quarantine attribute.** Gatekeeper accepted this copy before it ran, but a copy made
//!   by any program other than the Finder still carries the attribute, and App Translocation would
//!   run it from a random read-only folder again. So the attribute comes off the copy only when
//!   `spctl --assess --type execute` accepts the copy itself, as Gatekeeper's own check of a
//!   notarized Developer ID app; when it doesn't, the attribute stays and the system decides at
//!   the first open, as it did for the download.
//! - **After.** A process started here waits for this one to end, at most 30 seconds, then opens
//!   the copy in the Applications folder with `open`, so the two never run at once; the folder
//!   this copy was opened from goes to the Trash, and the core quits the app.
//! - **App Translocation.** The bundle given is the folder the person opened, never the random
//!   read-only one macOS runs a translocated copy from
//!   (`overcoil_platform_macos::process::main_bundle_origin`). When that folder is already the
//!   destination, as for a quarantined copy put in `/Applications` by something other than the
//!   Finder, nothing is copied: the attribute comes off as above and the copy opens again.
//!
//! The steps run Apple's own tools on Overcoil's bundle and wait for each, as the installation
//! steps run `lsregister` (`crate::installation`); each is behind [`MoveSystem`], so the tests run
//! every path against a fake.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::core::state::{MoveFailure, MoveOutcome};
use crate::core::strings;

/// The bundle's name in either Applications folder.
pub const APP: &str = "Overcoil.app";

/// The Applications folder for every user of the Mac.
pub const SHARED_FOLDER: &str = "/Applications";

/// How long Gatekeeper's assessment of the copy may take, as `scripts/bundle-checks.sh` bounds
/// it.
pub const ASSESS_WAIT: Duration = Duration::from_secs(60);

/// How long the copy in the Applications folder waits for this process to end before it opens.
pub const OPEN_WAIT_SECONDS: u32 = 30;

/// A bundle's version: `CFBundleShortVersionString`'s numbers, then `CFBundleVersion`, compared
/// in that order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct BundleVersion {
    pub release: Vec<u64>,
    pub build: u64,
}

impl BundleVersion {
    /// The version a property list names, none when its short version isn't dotted numbers. A
    /// build number that isn't one counts as 0.
    pub fn parse(short: &str, build: Option<&str>) -> Option<Self> {
        let release = short
            .trim()
            .split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect::<Option<Vec<u64>>>()?;
        Some(Self {
            release,
            build: build
                .and_then(|build| build.trim().parse().ok())
                .unwrap_or(0),
        })
    }
}

/// What the move asks of the platform.
pub trait MoveSystem {
    /// Whether anything is at `path`, a link included.
    fn exists(&self, path: &Path) -> bool;
    /// The version of the bundle at `bundle`, none when its property list can't be read.
    fn version(&self, bundle: &Path) -> Option<BundleVersion>;
    /// Whether this user can make a bundle in `folder`.
    fn writable(&self, folder: &Path) -> bool;
    fn make_folder(&self, folder: &Path) -> io::Result<()>;
    /// Whether the app is open from the bundle at `bundle`.
    fn open_from(&self, bundle: &Path) -> bool;
    /// Copies the bundle `from` to `to`, keeping its signature and attributes.
    fn copy(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Whether the bundle carries the download quarantine attribute.
    fn quarantined(&self, bundle: &Path) -> bool;
    /// Whether Gatekeeper accepts the bundle to run.
    fn gatekeeper_accepts(&self, bundle: &Path) -> bool;
    /// Takes the download quarantine attribute off everything in the bundle.
    fn remove_quarantine(&self, bundle: &Path) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Moves `path` to the login user's Trash.
    fn trash(&self, path: &Path) -> io::Result<()>;
    /// Removes `path` and everything in it.
    fn remove(&self, path: &Path) -> io::Result<()>;
    /// Opens the app at `app` once the process `pid` has ended.
    fn open_after(&self, pid: u32, app: &Path) -> io::Result<()>;
}

/// What a move is of: the folder the person opened this copy from, the login home and this
/// process's ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRequest {
    pub bundle: PathBuf,
    pub home: PathBuf,
    pub pid: u32,
}

/// Moves the copy `request` names into an Applications folder, saying each step that didn't go
/// as planned through `say`, and answers how it ended.
pub fn move_app(
    system: &dyn MoveSystem,
    request: &MoveRequest,
    say: &mut dyn FnMut(&str),
) -> MoveOutcome {
    let shared = Path::new(SHARED_FOLDER);
    let own = request.home.join("Applications");
    let installed = [shared.join(APP), own.join(APP)];
    let dest = match installed.iter().find(|location| system.exists(location)) {
        Some(found) => found.clone(),
        None if system.writable(shared) => shared.join(APP),
        None => {
            if !system.exists(&own)
                && let Err(error) = system.make_folder(&own)
            {
                say(&strings::move_step_failed(&own, &error.to_string()));
            }
            if !system.writable(&own) {
                return failed(MoveFailure::NoFolder);
            }
            own.join(APP)
        }
    };
    let app = || dest.to_string_lossy().into_owned();

    if dest == request.bundle {
        clear_quarantine(system, &dest, say);
        return open_then(
            system,
            request,
            &dest,
            MoveOutcome::Moved { app: app() },
            say,
        );
    }

    if system.exists(&dest) {
        let ours = system.version(&request.bundle);
        let theirs = system.version(&dest);
        if let (Some(ours), Some(theirs)) = (&ours, &theirs)
            && theirs > ours
        {
            say(&strings::move_newer_installed(&dest));
            return open_then(
                system,
                request,
                &dest,
                MoveOutcome::NewerInstalled { app: app() },
                say,
            );
        }
        if system.open_from(&dest) {
            return failed(MoveFailure::InstalledOpen);
        }
    }

    let folder = dest.parent().unwrap_or(shared);
    let staging = folder.join(format!(".{APP}.moving.{}", request.pid));
    if system.exists(&staging) {
        let _ = system.remove(&staging);
    }
    if let Err(error) = system.copy(&request.bundle, &staging) {
        say(&strings::move_step_failed(&staging, &error.to_string()));
        let _ = system.remove(&staging);
        return failed(MoveFailure::CopyFailed);
    }
    clear_quarantine(system, &staging, say);

    let replaced = folder.join(format!(".{APP}.replaced.{}", request.pid));
    let replacing = system.exists(&dest);
    if replacing && let Err(error) = system.rename(&dest, &replaced) {
        say(&strings::move_step_failed(&dest, &error.to_string()));
        let _ = system.remove(&staging);
        return failed(MoveFailure::ReplaceFailed);
    }
    if let Err(error) = system.rename(&staging, &dest) {
        say(&strings::move_step_failed(&dest, &error.to_string()));
        if replacing {
            let _ = system.rename(&replaced, &dest);
        }
        let _ = system.remove(&staging);
        return failed(if replacing {
            MoveFailure::ReplaceFailed
        } else {
            MoveFailure::CopyFailed
        });
    }
    if replacing && let Err(error) = system.trash(&replaced) {
        say(&strings::move_step_failed(&replaced, &error.to_string()));
        let _ = system.remove(&replaced);
    }

    let outcome = open_then(
        system,
        request,
        &dest,
        MoveOutcome::Moved { app: app() },
        say,
    );
    if matches!(outcome, MoveOutcome::Moved { .. })
        && let Err(error) = system.trash(&request.bundle)
    {
        say(&strings::move_step_failed(
            &request.bundle,
            &error.to_string(),
        ));
    }
    outcome
}

fn failed(failure: MoveFailure) -> MoveOutcome {
    MoveOutcome::Failed { failure }
}

/// Opens `app` once this process ends, answering `then`, or the failure to.
fn open_then(
    system: &dyn MoveSystem,
    request: &MoveRequest,
    app: &Path,
    then: MoveOutcome,
    say: &mut dyn FnMut(&str),
) -> MoveOutcome {
    match system.open_after(request.pid, app) {
        Ok(()) => then,
        Err(error) => {
            say(&strings::move_step_failed(app, &error.to_string()));
            failed(MoveFailure::OpenFailed)
        }
    }
}

/// Takes the download quarantine attribute off `bundle` only when Gatekeeper accepts it.
fn clear_quarantine(system: &dyn MoveSystem, bundle: &Path, say: &mut dyn FnMut(&str)) {
    if !system.quarantined(bundle) {
        return;
    }
    if !system.gatekeeper_accepts(bundle) {
        say(&strings::move_quarantine_kept(bundle));
        return;
    }
    if let Err(error) = system.remove_quarantine(bundle) {
        say(&strings::move_step_failed(bundle, &error.to_string()));
    }
}

/// The platform's tools: `ditto`, `xattr`, `spctl`, `plutil` and `pgrep`, the Trash through
/// Foundation on macOS, and `open` from a shell that waits for this process.
#[derive(Debug, Clone, Copy, Default)]
pub struct System;

const QUARANTINE: &str = "com.apple.quarantine";

impl System {
    /// Runs `program` with `options` and then `paths`, its output discarded, killed at `bound`.
    fn run(
        program: &str,
        options: &[&str],
        paths: &[&Path],
        bound: Duration,
    ) -> io::Result<ExitStatus> {
        let mut child = Command::new(program)
            .args(options)
            .args(paths)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if started.elapsed() >= bound {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{program} took more than {} s", bound.as_secs()),
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn succeeds(program: &str, options: &[&str], paths: &[&Path], bound: Duration) -> bool {
        Self::run(program, options, paths, bound).is_ok_and(|status| status.success())
    }

    /// Whether a process whose command line matches the extended regular expression `pattern`
    /// runs, through `pgrep -f`.
    pub(crate) fn running(pattern: &str) -> bool {
        Self::succeeds("/usr/bin/pgrep", &["-f", pattern], &[], STEP_WAIT)
    }

    fn checked(
        program: &str,
        options: &[&str],
        paths: &[&Path],
        bound: Duration,
    ) -> io::Result<()> {
        let status = Self::run(program, options, paths, bound)?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("{program} ended with {status}")))
        }
    }

    /// One key of a bundle's property list, through `plutil`.
    fn plist_value(bundle: &Path, key: &str) -> Option<String> {
        let output = Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(bundle.join("Contents/Info.plist"))
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
}

/// How long a tool other than Gatekeeper's assessment may take.
const STEP_WAIT: Duration = Duration::from_secs(300);

impl MoveSystem for System {
    fn exists(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }

    fn version(&self, bundle: &Path) -> Option<BundleVersion> {
        let short = Self::plist_value(bundle, "CFBundleShortVersionString")?;
        let build = Self::plist_value(bundle, "CFBundleVersion");
        BundleVersion::parse(&short, build.as_deref())
    }

    fn writable(&self, folder: &Path) -> bool {
        if !folder.is_dir() {
            return false;
        }
        let probe = folder.join(format!(".overcoil-can-write.{}", std::process::id()));
        let made = std::fs::create_dir(&probe).is_ok();
        let _ = std::fs::remove_dir(&probe);
        made
    }

    fn make_folder(&self, folder: &Path) -> io::Result<()> {
        std::fs::create_dir_all(folder)
    }

    fn open_from(&self, bundle: &Path) -> bool {
        let pattern = format!("^{}/Contents/MacOS/Overcoil( |$)", bundle.to_string_lossy());
        Self::succeeds("/usr/bin/pgrep", &["-f", &pattern], &[], STEP_WAIT)
    }

    fn copy(&self, from: &Path, to: &Path) -> io::Result<()> {
        Self::checked("/usr/bin/ditto", &[], &[from, to], STEP_WAIT)
    }

    fn quarantined(&self, bundle: &Path) -> bool {
        Self::succeeds("/usr/bin/xattr", &["-p", QUARANTINE], &[bundle], STEP_WAIT)
    }

    fn gatekeeper_accepts(&self, bundle: &Path) -> bool {
        Self::succeeds(
            "/usr/sbin/spctl",
            &["--assess", "--type", "execute"],
            &[bundle],
            ASSESS_WAIT,
        )
    }

    fn remove_quarantine(&self, bundle: &Path) -> io::Result<()> {
        Self::checked(
            "/usr/bin/xattr",
            &["-d", "-r", QUARANTINE],
            &[bundle],
            STEP_WAIT,
        )
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    fn trash(&self, path: &Path) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            overcoil_platform_macos::process::move_to_trash(path)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = path;
            Err(io::Error::from(io::ErrorKind::Unsupported))
        }
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_dir_all(path)
    }

    fn open_after(&self, pid: u32, app: &Path) -> io::Result<()> {
        use std::os::unix::process::CommandExt;
        // Started in a process group of its own and never waited for: it outlives this process,
        // which quits as soon as it has started.
        Command::new("/bin/sh")
            .arg("-c")
            .arg(open_script())
            .arg("overcoil-open")
            .arg(pid.to_string())
            .arg(app)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map(drop)
    }
}

/// The shell script that waits for the process `$1` to end, at most [`OPEN_WAIT_SECONDS`], and
/// then opens the app `$2`.
pub fn open_script() -> String {
    let checks = OPEN_WAIT_SECONDS * 4;
    format!(
        "i=0; while /bin/kill -0 \"$1\" 2>/dev/null && [ \"$i\" -lt {checks} ]; do /bin/sleep 0.25; i=$((i + 1)); done; exec /usr/bin/open \"$2\""
    )
}
