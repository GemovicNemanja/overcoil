//! Starting the update of the release the updater staged (`spec/scheduling/auto-update.md`, the
//! swap; decision 0046), for the core's `InstallUpdate` effect. The staged bundle must pass the
//! [`ReleaseVerifier`], its signature against the installed app's own team and designated
//! requirement and its notarization, again here, since the staged folder is the person's to
//! write; then its sealed
//! `Contents/Resources/update/update.sh` starts disclaimed, in a session of its own, with its
//! output going to `~/Library/Caches/Overcoil/updates/update.log`, and the app quits so the
//! script can swap the bundles. Nothing here decides when: the core does, from what the runtime
//! reports.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::programs::{Errors, Input, Program, Starter};

/// The caches folder the updater keeps under the login home.
pub fn caches(home: &Path) -> PathBuf {
    home.join("Library/Caches/Overcoil")
}

/// What starting an update needs: the installed bundle the app runs from, the staged bundle, the
/// login home and the app's own process ID, which the script waits to end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateStart {
    pub installed: PathBuf,
    pub staged_app: PathBuf,
    pub home: PathBuf,
    pub pid: u32,
}

/// The program that runs the staged bundle's `update.sh`: macOS's `/bin/bash` running it with
/// its output appended to the update log, since the app that started it quits and takes no
/// output, and the arguments the swap gives it.
pub fn program(start: &UpdateStart) -> Program {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let updates = caches(&start.home).join("updates");
    let args = vec![
        "-c".to_owned(),
        "exec \"$0\" \"$@\" >>\"$OC_UPDATE_LOG\" 2>&1".to_owned(),
        text(&start.staged_app.join("Contents/Resources/update/update.sh")),
        "--app".to_owned(),
        text(&start.installed),
        "--source".to_owned(),
        text(&start.staged_app),
        "--after-app-quits".to_owned(),
        start.pid.to_string(),
        "--newer-only".to_owned(),
        "--reopen-app".to_owned(),
        "--outcome".to_owned(),
        text(&updates.join("install.json")),
    ];
    let env: BTreeMap<String, String> = [
        ("HOME", text(&start.home)),
        ("PATH", "/usr/bin:/bin:/usr/sbin:/sbin".to_owned()),
        ("OC_UPDATE_LOG", text(&updates.join("update.log"))),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    Program {
        executable: PathBuf::from("/bin/bash"),
        args,
        cwd: start.home.clone(),
        env,
        input: Input::Null,
        errors: Errors::Discarded,
    }
}

/// What judges a staged release before the app starts its update: the one function that checks
/// a bundle against the installed app's own team and designated requirement and assesses its
/// notarization, `verify_release_bundle` of the installed bundle's own sealed `bundle-checks.sh`,
/// which [`SealedChecks`] runs. [`Unverified`] is the verifier of a platform without that check,
/// and refuses every bundle, so nothing installs unverified.
pub trait ReleaseVerifier {
    /// `Ok` when `staged` may replace `installed`; the refusal's reason otherwise.
    fn verify(&self, staged: &Path, installed: &Path) -> Result<(), String>;
}

/// The verifier of a build that carries none: every bundle is refused.
#[derive(Debug, Clone, Copy, Default)]
pub struct Unverified;

impl ReleaseVerifier for Unverified {
    fn verify(&self, _staged: &Path, _installed: &Path) -> Result<(), String> {
        Err("this build carries no release verifier".to_owned())
    }
}

/// The installed bundle's own sealed copy of `bundle-checks.sh`, which judges a staged bundle:
/// what judges a download is what the person already trusts, never something the download
/// brought (`spec/decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md`, point 5).
pub fn sealed_checks(installed: &Path) -> PathBuf {
    installed.join("Contents/Resources/update/bundle-checks.sh")
}

/// The check a [`SealedChecks`] runs: the script, the staged bundle and the installed bundle, in
/// that order, as `overcoil_platform_macos::release::verify_release` takes them.
pub type BundleCheck = fn(&Path, &Path, &Path) -> Result<(), String>;

/// The release verifier of a build that carries the check: it runs `check` with the installed
/// bundle's [`sealed_checks`], never the staged bundle's.
#[derive(Debug, Clone, Copy)]
pub struct SealedChecks {
    check: BundleCheck,
}

impl SealedChecks {
    pub fn new(check: BundleCheck) -> Self {
        Self { check }
    }
}

impl ReleaseVerifier for SealedChecks {
    fn verify(&self, staged: &Path, installed: &Path) -> Result<(), String> {
        (self.check)(&sealed_checks(installed), staged, installed)
    }
}

/// Starts the update when `verifier` accepts the staged bundle, after making the updates folder;
/// whether it started.
pub fn start(starter: &dyn Starter, verifier: &dyn ReleaseVerifier, start: &UpdateStart) -> bool {
    if let Err(reason) = verifier.verify(&start.staged_app, &start.installed) {
        eprintln!(
            "overcoil: the staged release at {} was refused, so it wasn\u{2019}t installed: {reason}",
            start.staged_app.display()
        );
        return false;
    }
    if let Err(error) = std::fs::create_dir_all(caches(&start.home).join("updates")) {
        eprintln!("overcoil: the updates folder could not be made: {error}");
        return false;
    }
    match starter.start(&program(start)) {
        Ok(_) => true,
        Err(error) => {
            eprintln!("overcoil: the update did not start: {error}");
            false
        }
    }
}
