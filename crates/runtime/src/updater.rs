//! The updater (`spec/scheduling/auto-update.md`, decision 0046): the runtime's own daily check
//! for a newer release whose tag the release key signed, which downloads its notarized zip with
//! the bundle's sealed `auto-update.sh`, has the staged bundle verified through
//! [`ReleaseVerifier`] and leaves it for the app to install.
//!
//! A check is no run. It has no run record, no occurrence, no problem and no history entry, and
//! no operation a client calls lists it: what it leaves is kept in `<support>/updater.json` and
//! read only by `update.status` on the approval endpoint, `doctor`'s `runtime.auto_update` and the
//! runtime log. It still takes a place of the running cap while it runs ([`Updater::places`]),
//! and a drain or the runtime's stop ends it as a cancellation ends a run.
//!
//! Besides the daily check, the app's opening asks for one (`decision.check_for_update` with
//! `opened`), and the runtime's start checks again while a check's failure is kept; neither
//! starts within [`MIN_GAP_MS`] of the last check, so an app or a runtime started again and again
//! doesn't ask the repository again and again.
//!
//! The due instants, the cursor's rules, the minimum gap and the outcome file are pure
//! ([`latest_due`], [`next_due`], [`decide`], [`unasked_refusal`], [`start_check_due`],
//! [`read_outcome`], [`read_install`]), so they are tested without a clock; [`run_loop`] drives
//! them.

use std::fs;
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use jiff::civil::Time;
use jiff::tz::TimeZone;
use overcoil_engine::process::{BoundedError, Groups, Invocation, run_bounded};
use overcoil_protocol::decisions::{
    CheckRefusal, StagedRelease, UpdateCheck, UpdateFailure, UpdateOutcome, UpdateStatusResult,
};
use overcoil_protocol::time::to_time;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};

use crate::runtime_log::Event;
use crate::server::Shared;

/// The settings file's key that turns the updater on (`spec/storage/settings.json`).
pub const SETTING: &str = "auto_update";

/// The hour of the day a check is due, in the Mac's time zone.
pub const CHECK_HOUR: i8 = 3;

/// How late a missed check may still run: 20 hours.
pub const LATE_BOUND_MS: i64 = 20 * 60 * 60 * 1000;

/// The least time between the last check, from its start or its end, and one the app's opening
/// or the runtime's start asks for: 10 minutes. The daily check and the person's own aren't held
/// by it.
pub const MIN_GAP_MS: i64 = 10 * 60 * 1000;

/// How often the updater evaluates at most, so a Mac that slept through 03:00 checks within
/// minutes of its wake.
pub const EVALUATE_EVERY: Duration = Duration::from_secs(5 * 60);

/// How long a check may run before its group is stopped.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(3600);

/// The file the updater keeps under the support directory.
pub const STATE_FILE: &str = "updater.json";

/// The notification item of an install, which a click opens.
pub const INSTALLED_ITEM: &str = "update-installed";

/// The bundle-relative folder of the updater's sealed scripts.
const UPDATE_DIR: &str = "Contents/Resources/update";

/// The largest outcome file read, in bytes: it is one small object.
const OUTCOME_LIMIT: u64 = 4096;

/// Where a check finds what it runs and keeps what it builds.
#[derive(Clone)]
pub struct Setup {
    /// The installed `Overcoil.app` the runtime runs from.
    pub app: PathBuf,
    /// `~/Library/Caches/Overcoil`.
    pub cache: PathBuf,
    /// The program the script runs under: `/bin/bash`, never the bundled one, which macOS would
    /// judge by Overcoil's bundle.
    pub program: PathBuf,
    /// How the check's process group starts: disclaimed (decision 0029).
    pub groups: Arc<dyn Groups>,
    /// A check's bound.
    pub timeout: Duration,
    /// How often the updater evaluates at most.
    pub every: Duration,
    /// What judges a staged bundle before it counts as staged.
    pub verifier: Arc<dyn ReleaseVerifier>,
}

/// What judges a release the check staged: its signature against the installed app's own team
/// and designated requirement, and macOS's assessment of its notarization. One function does
/// this for the runtime and the app, `verify_release_bundle` of the installed bundle's own sealed
/// `bundle-checks.sh`, which [`SealedChecks`] runs; [`Unverified`] is the verifier of a platform
/// without that check, and refuses every bundle, so nothing installs unverified.
pub trait ReleaseVerifier: Send + Sync {
    /// `Ok` when `staged` may replace `installed`; the refusal's reason otherwise, for standard
    /// error only.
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
    installed.join(UPDATE_DIR).join("bundle-checks.sh")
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

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Setup")
            .field("app", &self.app)
            .field("cache", &self.cache)
            .field("program", &self.program)
            .field("timeout", &self.timeout)
            .field("every", &self.every)
            .finish_non_exhaustive()
    }
}

impl Setup {
    /// The installed bundle `app` with the account's caches under `home`, and the defaults.
    pub fn installed(
        app: PathBuf,
        home: &Path,
        groups: Arc<dyn Groups>,
        verifier: Arc<dyn ReleaseVerifier>,
    ) -> Self {
        Self {
            app,
            cache: home.join("Library/Caches/Overcoil"),
            program: PathBuf::from("/bin/bash"),
            groups,
            timeout: CHECK_TIMEOUT,
            every: EVALUATE_EVERY,
            verifier,
        }
    }

    pub fn script(&self) -> PathBuf {
        self.app.join(UPDATE_DIR).join("auto-update.sh")
    }

    pub fn signers(&self) -> PathBuf {
        self.app.join(UPDATE_DIR).join("release-signers")
    }

    /// The bare repository the check fetches tag objects into.
    pub fn tags(&self) -> PathBuf {
        self.cache.join("tags.git")
    }

    pub fn staged(&self) -> PathBuf {
        self.cache.join("staged")
    }

    /// The staged bundle of `version`.
    pub fn staged_app(&self, version: &str) -> PathBuf {
        self.staged().join(version).join("Overcoil.app")
    }

    pub fn tmp(&self) -> PathBuf {
        self.cache.join("tmp")
    }

    /// What `update.sh --outcome` writes (`spec/scheduling/auto-update.md`, after the swap).
    pub fn install_outcome(&self) -> PathBuf {
        self.cache.join("updates/install.json")
    }
}

/// The installed `Overcoil.app` that holds the runtime helper's executable `executable`, when it
/// is `~/Applications/Overcoil.app` or `/Applications/Overcoil.app` compared as written
/// (decision 0035); none for a runtime anywhere else, such as a cargo build.
pub fn installed_bundle(executable: &Path, home: &Path) -> Option<PathBuf> {
    let names = [
        "OvercoilRuntime",
        "MacOS",
        "Contents",
        "OvercoilRuntime.app",
        "LoginItems",
        "Library",
        "Contents",
    ];
    let mut at = executable;
    for name in names {
        if at.file_name()? != name {
            return None;
        }
        at = at.parent()?;
    }
    let app = at.to_path_buf();
    (app == home.join("Applications/Overcoil.app")
        || app == Path::new("/Applications/Overcoil.app"))
    .then_some(app)
}

/// The latest instant at or before `now_ms` at which a check was due: 03:00 of `now_ms`'s day in
/// `zone`, or of the day before when that is still ahead. A 03:00 a transition skips is the first
/// instant after the gap, and one it repeats is the first of the two.
pub fn latest_due(zone: &TimeZone, now_ms: i64) -> Option<i64> {
    let now = Timestamp::from_millisecond(now_ms)
        .ok()?
        .to_zoned(zone.clone());
    let at = |date: jiff::civil::Date| {
        date.to_datetime(Time::constant(CHECK_HOUR, 0, 0, 0))
            .to_zoned(zone.clone())
            .ok()
            .map(|zoned| zoned.timestamp().as_millisecond())
    };
    let today = at(now.date())?;
    if today <= now_ms {
        Some(today)
    } else {
        at(now.date().yesterday().ok()?)
    }
}

/// The first instant after `now_ms` at which a check is due.
pub fn next_due(zone: &TimeZone, now_ms: i64) -> Option<i64> {
    let latest = latest_due(zone, now_ms)?;
    let day = Timestamp::from_millisecond(latest)
        .ok()?
        .to_zoned(zone.clone())
        .date()
        .tomorrow()
        .ok()?;
    day.to_datetime(Time::constant(CHECK_HOUR, 0, 0, 0))
        .to_zoned(zone.clone())
        .ok()
        .map(|zoned| zoned.timestamp().as_millisecond())
}

/// What one evaluation does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Nothing is due after the cursor.
    Wait,
    /// The due instant is too late, or there is no cursor yet: the cursor moves to it, and no
    /// check runs.
    Settle(i64),
    /// A check runs for the due instant, and the cursor moves to it once it ends.
    Check(i64),
}

/// The cursor's rules (`spec/scheduling/auto-update.md`, when it checks): no cursor settles the
/// latest due instant, so a new installation checks first at the next one; a due instant after
/// the cursor runs a check when it is at most [`LATE_BOUND_MS`] late and is settled otherwise.
pub fn decide(cursor: Option<i64>, latest: i64, now_ms: i64) -> Decision {
    match cursor {
        None => Decision::Settle(latest),
        Some(cursor) if latest <= cursor => Decision::Wait,
        Some(_) if now_ms.saturating_sub(latest) <= LATE_BOUND_MS => Decision::Check(latest),
        Some(_) => Decision::Settle(latest),
    }
}

/// Whether `at`, a check's start or end, is less than [`MIN_GAP_MS`] before `now_ms`. An instant
/// after `now_ms`, as after the clock was set back, holds nothing, so a clock moved back doesn't
/// stop the checks it asks for.
pub fn within_gap(at: Option<i64>, now_ms: i64) -> bool {
    at.is_some_and(|at| {
        let since = now_ms.saturating_sub(at);
        (0..MIN_GAP_MS).contains(&since)
    })
}

/// Why a check the app's opening asks for, or the runtime's start, doesn't start, once the
/// refusals every check has passed: an install's failure is kept, which a check would clear
/// before the person reads it, or the last check ended, or one this runtime started began, less
/// than [`MIN_GAP_MS`] before `now_ms` (`spec/scheduling/auto-update.md`, when it checks).
pub fn unasked_refusal(kept: &Kept, started_ms: Option<i64>, now_ms: i64) -> Option<CheckRefusal> {
    if kept
        .failure
        .as_ref()
        .is_some_and(|failure| is_install_failure(failure.reason))
    {
        Some(CheckRefusal::InstallFailure)
    } else if within_gap(kept.last_check.as_ref().map(|check| check.at_ms), now_ms)
        || within_gap(started_ms, now_ms)
    {
        Some(CheckRefusal::CheckedRecently)
    } else {
        None
    }
}

/// Whether the runtime's first evaluation checks again: a check's failure is kept, and nothing
/// [`unasked_refusal`] names holds it.
pub fn start_check_due(kept: &Kept, started_ms: Option<i64>, now_ms: i64) -> bool {
    kept.failure.is_some() && unasked_refusal(kept, started_ms, now_ms).is_none()
}

/// Whether `reason` is an install's failure, which the update the app started left, rather than
/// a check's.
fn is_install_failure(reason: UpdateOutcome) -> bool {
    matches!(
        reason,
        UpdateOutcome::InstallFailed | UpdateOutcome::InstallRolledBack
    )
}

/// What the script wrote: its outcome and the version it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub outcome: UpdateOutcome,
    pub version: Option<String>,
}

impl Outcome {
    fn only(outcome: UpdateOutcome) -> Self {
        Self {
            outcome,
            version: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    outcome: String,
    version: Option<String>,
}

/// A version of the form a release tag names: three numbers without leading zeros.
pub fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 9
                && part.bytes().all(|b| b.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'))
        })
}

/// Whether `later` is a later version than `earlier`; neither being a version answers false.
pub fn is_later(later: &str, earlier: &str) -> bool {
    let parse = |text: &str| -> Option<Vec<u64>> {
        is_version(text).then(|| text.split('.').filter_map(|p| p.parse().ok()).collect())
    };
    matches!((parse(later), parse(earlier)), (Some(a), Some(b)) if a > b)
}

/// The script's outcome from its bytes: `script_failed` for anything but one object with a code
/// a check can end with and a version of the release form where one is named, required for
/// `staged`. The runtime's own codes are refused from a script.
pub fn read_outcome(bytes: &[u8]) -> Outcome {
    let failed = Outcome::only(UpdateOutcome::ScriptFailed);
    let Ok(written) = serde_json::from_slice::<Written>(bytes) else {
        return failed;
    };
    let Some(outcome) = UpdateOutcome::ALL
        .iter()
        .copied()
        .find(|outcome| outcome.as_str() == written.outcome)
    else {
        return failed;
    };
    if matches!(
        outcome,
        UpdateOutcome::TimedOut
            | UpdateOutcome::ScriptFailed
            | UpdateOutcome::NotStarted
            | UpdateOutcome::VerificationFailed
            | UpdateOutcome::InstallFailed
            | UpdateOutcome::InstallRolledBack
    ) {
        return failed;
    }
    let version = match written.version {
        Some(version) if is_version(&version) => Some(version),
        Some(_) => return failed,
        None => None,
    };
    if outcome == UpdateOutcome::Staged && version.is_none() {
        return failed;
    }
    Outcome { outcome, version }
}

/// What the update the app started left (`update.sh --outcome`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    Installed { from: String, to: String },
    RolledBack { to: String },
    NotUpdated { to: String },
}

#[derive(Deserialize)]
struct WrittenInstall {
    outcome: String,
    from: String,
    to: String,
}

/// The install outcome from its bytes, or none for anything malformed.
pub fn read_install(bytes: &[u8]) -> Option<Install> {
    let written: WrittenInstall = serde_json::from_slice(bytes).ok()?;
    if !is_version(&written.to) || !is_version(&written.from) {
        return None;
    }
    match written.outcome.as_str() {
        "installed" => Some(Install::Installed {
            from: written.from,
            to: written.to,
        }),
        "rolled_back" => Some(Install::RolledBack { to: written.to }),
        "not_updated" => Some(Install::NotUpdated { to: written.to }),
        _ => None,
    }
}

/// What the updater keeps in `<support>/updater.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    pub cursor_ms: Option<i64>,
    pub last_check: Option<KeptCheck>,
    pub failure: Option<KeptFailure>,
    /// The version a check staged and no install has taken yet.
    pub staged: Option<String>,
    /// The version whose install rolled back, skipped until a newer one is tagged.
    pub skip_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptCheck {
    pub at_ms: i64,
    pub outcome: UpdateOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptFailure {
    pub reason: UpdateOutcome,
    pub version: Option<String>,
    pub at_ms: i64,
}

impl Kept {
    /// Records a check's end: a failure stands until a check ends well, and a staged release is
    /// kept until it is installed.
    pub fn checked(&mut self, at_ms: i64, ended: &Outcome) {
        self.last_check = Some(KeptCheck {
            at_ms,
            outcome: ended.outcome,
        });
        if ended.outcome.is_failure() {
            self.failure = Some(KeptFailure {
                reason: ended.outcome,
                version: ended.version.clone(),
                at_ms,
            });
        } else {
            self.failure = None;
        }
        if ended.outcome == UpdateOutcome::Staged {
            self.staged.clone_from(&ended.version);
        }
    }

    /// Records what the update the app started left, at the start of `running` version.
    pub fn installed(&mut self, at_ms: i64, install: &Install, running: &str) {
        match install {
            Install::Installed { to, .. } if to == running => {
                self.failure = None;
                if self
                    .staged
                    .as_deref()
                    .is_none_or(|staged| !is_later(staged, running))
                {
                    self.staged = None;
                }
            }
            Install::Installed { to, .. } | Install::NotUpdated { to } => {
                self.failure = Some(KeptFailure {
                    reason: UpdateOutcome::InstallFailed,
                    version: Some(to.clone()),
                    at_ms,
                });
            }
            Install::RolledBack { to } => {
                self.failure = Some(KeptFailure {
                    reason: UpdateOutcome::InstallRolledBack,
                    version: Some(to.clone()),
                    at_ms,
                });
                self.skip_version = Some(to.clone());
                if self.staged.as_deref() == Some(to) {
                    self.staged = None;
                }
            }
        }
    }
}

/// The updater's state in the runtime.
pub struct Updater {
    setup: Option<Setup>,
    state_path: PathBuf,
    kept: Mutex<Kept>,
    /// Whether a check holds a place of the running cap.
    holding: AtomicBool,
    /// Whether a check is under way, from taking its place to its end.
    checking: AtomicBool,
    /// Whether the person or the app's opening asked for a check now
    /// (`decision.check_for_update`).
    requested: AtomicBool,
    /// Whether the evaluation that may check again at the start is still to come.
    at_start: AtomicBool,
    /// When the last check this runtime started began, or [`i64::MIN`] before the first: a check
    /// a drain or the stop ends records no end, and still counts for the minimum gap.
    started_ms: AtomicI64,
    /// Wakes the loop: a change of the setting, an undrain, a place freed.
    nudge: Notify,
    /// True while the runtime drains, which stops a check under way.
    drained: watch::Sender<bool>,
}

impl Updater {
    /// The updater for `setup`, its state read from `support`; an unreadable file is no state.
    pub fn new(setup: Option<Setup>, support: &Path) -> Self {
        let state_path = support.join(STATE_FILE);
        let kept = fs::read(&state_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            setup,
            state_path,
            kept: Mutex::new(kept),
            holding: AtomicBool::new(false),
            checking: AtomicBool::new(false),
            requested: AtomicBool::new(false),
            at_start: AtomicBool::new(true),
            started_ms: AtomicI64::new(i64::MIN),
            nudge: Notify::new(),
            drained: watch::channel(false).0,
        }
    }

    pub fn setup(&self) -> Option<&Setup> {
        self.setup.as_ref()
    }

    /// How many places of the running cap a check holds now: 0 or 1.
    pub fn places(&self) -> u64 {
        u64::from(self.holding.load(Ordering::SeqCst))
    }

    /// What the updater keeps now.
    pub fn kept(&self) -> Kept {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// When the last check this runtime started began.
    fn started(&self) -> Option<i64> {
        let at = self.started_ms.load(Ordering::SeqCst);
        (at != i64::MIN).then_some(at)
    }

    /// Whether a check is under way or asked for.
    pub fn is_checking(&self) -> bool {
        self.checking.load(Ordering::SeqCst) || self.requested.load(Ordering::SeqCst)
    }

    /// Wakes the loop.
    pub fn nudge(&self) {
        self.nudge.notify_one();
    }

    /// The runtime drains: a check under way stops, and none starts.
    pub fn drain(&self) {
        self.drained.send_replace(true);
    }

    /// The runtime takes runs again.
    pub fn undrain(&self) {
        self.drained.send_replace(false);
        self.nudge();
    }

    /// Changes what is kept and writes it, beside the file and renamed into place. A write that
    /// fails is said on standard error and kept in memory.
    fn change(&self, change: impl FnOnce(&mut Kept)) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut kept);
        if let Err(error) = write_kept(&self.state_path, &kept) {
            eprintln!(
                "overcoil-runtime: the updater\u{2019}s state was not written to {}: {error}",
                self.state_path.display()
            );
        }
    }

    /// `update.status` and `doctor`'s facts: `auto_update` as read, the staged release while its
    /// bundle is there, the last check, the failure, and the next due instant while the setting is
    /// on and the runtime runs from an installed copy.
    pub fn status(&self, auto_update: bool, zone: &TimeZone, now_ms: i64) -> UpdateStatusResult {
        let kept = self.kept();
        let staged = match (&self.setup, &kept.staged) {
            (Some(setup), Some(version)) if setup.staged_app(version).is_dir() => {
                Some(StagedRelease {
                    version: version.clone(),
                    app: setup.staged_app(version).to_string_lossy().into_owned(),
                })
            }
            _ => None,
        };
        UpdateStatusResult {
            auto_update,
            staged,
            last_check: kept.last_check.map(|check| UpdateCheck {
                at: to_time(check.at_ms),
                outcome: check.outcome,
            }),
            failure: if auto_update {
                kept.failure.map(|failure| UpdateFailure {
                    reason: failure.reason,
                    version: failure.version,
                    at: to_time(failure.at_ms),
                })
            } else {
                None
            },
            next_check_at: (auto_update && self.setup.is_some())
                .then(|| next_due(zone, now_ms))
                .flatten()
                .map(to_time),
        }
    }
}

fn write_kept(path: &Path, kept: &Kept) -> io::Result<()> {
    let bytes = serde_json::to_vec(kept).map_err(io::Error::other)?;
    let partial = path.with_extension("json.partial");
    let _ = fs::remove_file(&partial);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&partial)?;
    io::Write::write_all(&mut file, &bytes)?;
    file.sync_all()?;
    fs::rename(&partial, path)
}

/// The setting's value in force: false in lockdown or when the chain can't be read.
pub async fn auto_update_in_force(shared: &Arc<Shared>) -> bool {
    shared
        .with_store(|store| {
            if store.integrity().lockdown().is_some() {
                return false;
            }
            store.records().is_ok_and(|records| {
                crate::settings_file::safety::in_force_bool(
                    &records,
                    SETTING,
                    &crate::settings_file::resolve::Context::default(),
                ) == Some(true)
            })
        })
        .await
        .unwrap_or(false)
}

/// At the start: reads and removes what the update the app started left, posts the install's
/// notification and logs it (`spec/scheduling/auto-update.md`, after the swap).
pub fn after_install(shared: &Arc<Shared>) {
    let updater = &shared.updater;
    let Some(setup) = updater.setup() else {
        return;
    };
    let path = setup.install_outcome();
    let Ok(bytes) = read_bounded(&path) else {
        return;
    };
    if let Err(error) = fs::remove_file(&path) {
        eprintln!(
            "overcoil-runtime: {} was not removed: {error}",
            path.display()
        );
    }
    let Some(install) = read_install(&bytes) else {
        eprintln!(
            "overcoil-runtime: {} is not an install outcome, so it was ignored",
            path.display()
        );
        return;
    };
    let now = shared.now_ms();
    let running = shared.product_version.clone();
    updater.change(|kept| kept.installed(now, &install, &running));
    match &install {
        Install::Installed { from, to } if *to == running => {
            shared.log.record(&Event::UpdateInstalled {
                version: to.clone(),
                from: from.clone(),
            });
            shared.notifier.post(&installed_notice(to, from));
            let staged = setup.staged().join(to);
            if let Err(error) = fs::remove_dir_all(&staged)
                && error.kind() != io::ErrorKind::NotFound
            {
                eprintln!(
                    "overcoil-runtime: {} was not removed: {error}",
                    staged.display()
                );
            }
        }
        Install::Installed { to, .. } | Install::NotUpdated { to } => {
            shared.log.record(&Event::UpdateRolledBack {
                outcome: UpdateOutcome::InstallFailed,
                version: to.clone(),
            });
        }
        Install::RolledBack { to } => {
            shared.log.record(&Event::UpdateRolledBack {
                outcome: UpdateOutcome::InstallRolledBack,
                version: to.clone(),
            });
        }
    }
}

/// The notice after an install: its click opens [`INSTALLED_ITEM`].
pub fn installed_notice(version: &str, from: &str) -> crate::notifications::Notice {
    crate::notifications::Notice {
        item: INSTALLED_ITEM.to_owned(),
        opens: INSTALLED_ITEM.to_owned(),
        title: format!("Overcoil {version} is installed"),
        body: format!("It replaced {from}."),
    }
}

fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut io::Read::take(file, OUTCOME_LIMIT + 1), &mut bytes)?;
    if bytes.len() as u64 > OUTCOME_LIMIT {
        return Err(io::Error::other("the outcome file is too long"));
    }
    Ok(bytes)
}

/// Evaluates at start, whenever it is nudged and at most every [`Setup::every`], until `stop`.
pub async fn run_loop(shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    let Some(every) = shared.updater.setup().map(|setup| setup.every) else {
        return;
    };
    // The first evaluation waits one interval, so the settings file's first read is judged
    // before the setting is read.
    loop {
        tokio::select! {
            _ = stop.changed() => {}
            () = shared.updater.nudge.notified() => {}
            () = tokio::time::sleep(every) => {}
        }
        if *stop.borrow() {
            return;
        }
        evaluate(&shared, &mut stop).await;
    }
}

/// One evaluation: nothing while the runtime drains or stops or the setting reads off;
/// otherwise the cursor's rules, and a check when one is due.
pub async fn evaluate(shared: &Arc<Shared>, stop: &mut watch::Receiver<bool>) {
    let updater = &shared.updater;
    if updater.setup().is_none()
        || shared.is_draining()
        || shared.shutting_down.load(Ordering::SeqCst)
    {
        return;
    }
    if !auto_update_in_force(shared).await {
        return;
    }
    let now = shared.now_ms();
    let zone = shared.clock.time_zone();
    let Some(latest) = latest_due(&zone, now) else {
        return;
    };
    // A check the person or the app's opening asked for runs now, and moves no cursor; so does
    // the one the first evaluation after the start makes while a check's failure is kept.
    let at_start = updater.at_start.swap(false, Ordering::SeqCst)
        && start_check_due(&updater.kept(), updater.started(), now);
    let asked = updater.requested.swap(false, Ordering::SeqCst) || at_start;
    let due = match decide(updater.kept().cursor_ms, latest, now) {
        Decision::Check(due) => Some(Some(due)),
        Decision::Settle(due) => {
            updater.change(|kept| kept.cursor_ms = Some(due));
            asked.then_some(None)
        }
        Decision::Wait => asked.then_some(None),
    };
    if let Some(due) = due {
        updater.checking.store(true, Ordering::SeqCst);
        updater.started_ms.store(now, Ordering::SeqCst);
        let ended = check(shared, stop).await;
        updater.checking.store(false, Ordering::SeqCst);
        if let Some(ended) = ended {
            let ended = judged(shared, ended);
            let at = shared.now_ms();
            updater.change(|kept| {
                if let Some(due) = due {
                    kept.cursor_ms = Some(due);
                }
                kept.checked(at, &ended);
            });
            shared.log.record(&Event::UpdateChecked {
                outcome: ended.outcome,
                version: ended.version.clone(),
            });
            shared.needs_you_changed();
        }
    }
}

/// `decision.check_for_update`: a check now, when the runtime runs from an installed copy, the
/// setting is on, it doesn't drain and runs none (`spec/policy/decisions.md`); one the app's
/// opening asks for, `opened`, also only when [`unasked_refusal`] names nothing.
pub async fn check_for_update(
    shared: &Arc<Shared>,
    params: &serde_json::Map<String, serde_json::Value>,
) -> Result<
    serde_json::Map<String, serde_json::Value>,
    Box<overcoil_protocol::envelope::ProtocolError>,
> {
    use overcoil_protocol::decisions::{
        DecisionCheckForUpdateParams, DecisionCheckForUpdateResult,
    };
    let asked: DecisionCheckForUpdateParams = crate::ops::parse_params(params)?;
    let updater = &shared.updater;
    let refused = if updater.setup().is_none() {
        Some(CheckRefusal::NotInstalled)
    } else if !auto_update_in_force(shared).await {
        Some(CheckRefusal::AutoUpdateOff)
    } else if shared.is_draining() {
        Some(CheckRefusal::Draining)
    } else if updater.is_checking() {
        Some(CheckRefusal::Checking)
    } else if asked.opened
        && let Some(refusal) = unasked_refusal(&updater.kept(), updater.started(), shared.now_ms())
    {
        Some(refusal)
    } else if updater.requested.swap(true, Ordering::SeqCst) {
        Some(CheckRefusal::Checking)
    } else {
        updater.nudge();
        None
    };
    crate::decisions::to_map(&DecisionCheckForUpdateResult {
        started: refused.is_none(),
        refused,
    })
}

/// What a check that staged a release ends with once the runtime judged it: the release must be
/// later than this runtime's own version and pass the [`ReleaseVerifier`]; otherwise its staged
/// folder goes, and the outcome is `up_to_date` or `verification_failed`.
fn judged(shared: &Shared, ended: Outcome) -> Outcome {
    let Some(setup) = shared.updater.setup() else {
        return ended;
    };
    let (UpdateOutcome::Staged, Some(version)) = (ended.outcome, ended.version.as_deref()) else {
        return ended;
    };
    let refused = if !is_later(version, &shared.product_version) {
        Some(UpdateOutcome::UpToDate)
    } else if let Err(reason) = setup
        .verifier
        .verify(&setup.staged_app(version), &setup.app)
    {
        eprintln!("overcoil-runtime: the staged release {version} was refused: {reason}");
        Some(UpdateOutcome::VerificationFailed)
    } else {
        None
    };
    let Some(outcome) = refused else {
        return ended;
    };
    let folder = setup.staged().join(version);
    if let Err(error) = fs::remove_dir_all(&folder)
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!(
            "overcoil-runtime: {} was not removed: {error}",
            folder.display()
        );
    }
    Outcome {
        outcome,
        version: (outcome == UpdateOutcome::VerificationFailed).then(|| version.to_owned()),
    }
}

/// Holds the check's place while it lives, and gives it back however the check ends.
struct Place<'a>(&'a Arc<Shared>);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.updater.holding.store(false, Ordering::SeqCst);
        self.0.executor.notify_one();
    }
}

/// Takes a place of the running cap, with the store held as a dispatch holds it, so a run and
/// the check never take the last place together; waits while none is free. None once the runtime
/// drains or stops.
async fn take_place<'a>(
    shared: &'a Arc<Shared>,
    stop: &mut watch::Receiver<bool>,
) -> Option<Place<'a>> {
    let mut drained = shared.updater.drained.subscribe();
    loop {
        if *stop.borrow() || *drained.borrow() || shared.shutting_down.load(Ordering::SeqCst) {
            return None;
        }
        let held = Arc::clone(shared);
        let took = shared
            .with_store(move |store| {
                let (running, _) = store.run_counts().ok()?;
                (running < held.limits.running()).then(|| {
                    held.updater.holding.store(true, Ordering::SeqCst);
                })
            })
            .await
            .ok()
            .flatten();
        if took.is_some() {
            return Some(Place(shared));
        }
        tokio::select! {
            _ = stop.changed() => {}
            _ = drained.changed() => {}
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

/// Runs one check to its outcome, or none when a drain or the runtime's stop ended it.
async fn check(shared: &Arc<Shared>, stop: &mut watch::Receiver<bool>) -> Option<Outcome> {
    let setup = shared.updater.setup()?.clone();
    let place = take_place(shared, stop).await?;
    let tmp = setup.tmp();
    let outcome_file = tmp.join("outcome.json");
    if let Err(error) = fresh_folder(&tmp) {
        eprintln!(
            "overcoil-runtime: the updater\u{2019}s folder {} could not be made: {error}",
            tmp.display()
        );
        drop(place);
        return Some(Outcome::only(UpdateOutcome::NotStarted));
    }
    let invocation = invocation(shared, &setup, &tmp, &outcome_file);
    let mut drained = shared.updater.drained.subscribe();
    let ran = tokio::select! {
        ran = run_bounded(&invocation, Arc::clone(&setup.groups), setup.timeout, 0) => ran,
        // Dropping the run stops its group.
        _ = stop.changed() => return None,
        _ = drained.changed() => return None,
    };
    drop(place);
    Some(match ran {
        Ok(_) => read_bounded(&outcome_file).map_or_else(
            |_| Outcome::only(UpdateOutcome::ScriptFailed),
            |bytes| read_outcome(&bytes),
        ),
        Err(BoundedError::TimedOut) => Outcome::only(UpdateOutcome::TimedOut),
        Err(BoundedError::Spawn(error)) => {
            eprintln!("overcoil-runtime: the updater\u{2019}s check did not start: {error}");
            Outcome::only(UpdateOutcome::NotStarted)
        }
        Err(BoundedError::Io(_)) => Outcome::only(UpdateOutcome::ScriptFailed),
    })
}

/// Empties `folder` and makes it `0700`, refusing one that is a link.
fn fresh_folder(folder: &Path) -> io::Result<()> {
    match fs::symlink_metadata(folder) {
        Ok(meta) if meta.file_type().is_symlink() => fs::remove_file(folder)?,
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(folder)?,
        Ok(_) => fs::remove_file(folder)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::create_dir_all(folder)?;
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))
}

/// The check's invocation: `/bin/bash` and the sealed script with its arguments, in `HOME`, with
/// the environment `spec/scheduling/auto-update.md` names and nothing else.
pub fn invocation(shared: &Shared, setup: &Setup, tmp: &Path, outcome: &Path) -> Invocation {
    let home = shared.user.home.clone();
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let mut args = vec![
        text(&setup.script()),
        "--app".to_owned(),
        text(&setup.app),
        "--staged".to_owned(),
        text(&setup.staged()),
        "--tags".to_owned(),
        text(&setup.tags()),
        "--signers".to_owned(),
        text(&setup.signers()),
        "--outcome".to_owned(),
        text(outcome),
    ];
    if let Some(skip) = shared.updater.kept().skip_version {
        args.push("--skip".to_owned());
        args.push(skip);
    }
    let env = [
        ("HOME", text(&home)),
        ("USER", shared.user.name.clone()),
        ("LOGNAME", shared.user.name.clone()),
        ("LANG", overcoil_engine::environment::LANG.to_owned()),
        ("PATH", "/usr/bin:/bin:/usr/sbin:/sbin".to_owned()),
        ("TMPDIR", format!("{}/", text(tmp).trim_end_matches('/'))),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    Invocation {
        executable: setup.program.clone(),
        args,
        cwd: home,
        env,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone() -> TimeZone {
        TimeZone::get("Europe/Belgrade").unwrap()
    }

    fn ms(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_millisecond()
    }

    #[test]
    fn the_latest_due_instant_is_todays_three_oclock_once_it_passed() {
        // 2026-12-16 is winter time, UTC+1.
        assert_eq!(
            latest_due(&zone(), ms("2026-12-16T02:00:00Z")),
            Some(ms("2026-12-16T02:00:00Z"))
        );
        assert_eq!(
            latest_due(&zone(), ms("2026-12-16T01:59:59Z")),
            Some(ms("2026-12-15T02:00:00Z"))
        );
        assert_eq!(
            next_due(&zone(), ms("2026-12-16T02:00:00Z")),
            Some(ms("2026-12-17T02:00:00Z"))
        );
    }

    #[test]
    fn a_day_with_a_transition_has_one_due_instant() {
        let zone = TimeZone::get("Europe/Berlin").unwrap();
        // 2026-03-29: 02:00 becomes 03:00 CEST (UTC+2).
        assert_eq!(
            latest_due(&zone, ms("2026-03-29T12:00:00Z")),
            Some(ms("2026-03-29T01:00:00Z"))
        );
        // 2026-10-25: 03:00 CEST becomes 02:00 CET, so 03:00 happens once, at UTC+1.
        assert_eq!(
            latest_due(&zone, ms("2026-10-25T12:00:00Z")),
            Some(ms("2026-10-25T02:00:00Z"))
        );
        // The next check after each day before a transition is that day's 03:00 local time.
        assert_eq!(
            next_due(&zone, ms("2026-03-28T12:00:00Z")),
            Some(ms("2026-03-29T01:00:00Z"))
        );
        assert_eq!(
            next_due(&zone, ms("2026-10-24T12:00:00Z")),
            Some(ms("2026-10-25T02:00:00Z"))
        );
        // Before 03:00 on the morning of a transition, the latest was the day before's.
        assert_eq!(
            latest_due(&zone, ms("2026-03-29T00:30:00Z")),
            Some(ms("2026-03-28T02:00:00Z"))
        );
    }

    /// In a zone whose transitions skip and repeat 03:00 itself, the skipped day's check is its
    /// first instant after the gap, 04:00 daylight time, and the repeated day's is the first of
    /// the two, 03:00 daylight time (`spec/scheduling/occurrences.md`, time rules).
    #[test]
    fn a_three_oclock_a_transition_skips_or_repeats_is_resolved_as_schedules_resolve_it() {
        // Day 67 is 8 March and day 305 is 1 November, counting no leap day.
        let zone = TimeZone::posix("EST5EDT,J67/3,J305/4").unwrap();
        // 2026-03-08: 03:00 EST becomes 04:00 EDT (UTC-4).
        assert_eq!(
            next_due(&zone, ms("2026-03-07T12:00:00Z")),
            Some(ms("2026-03-08T08:00:00Z"))
        );
        // 2026-11-01: 04:00 EDT becomes 03:00 EST, so 03:00 happens twice; the first is EDT's.
        assert_eq!(
            next_due(&zone, ms("2026-10-31T12:00:00Z")),
            Some(ms("2026-11-01T07:00:00Z"))
        );
        // The second 03:00, EST's, is no second due instant.
        for now in ["2026-11-01T07:30:00Z", "2026-11-01T08:30:00Z"] {
            assert_eq!(
                latest_due(&zone, ms(now)),
                Some(ms("2026-11-01T07:00:00Z")),
                "{now}"
            );
        }
    }

    #[test]
    fn the_cursor_runs_a_check_within_twenty_hours_and_settles_one_later() {
        let due = ms("2026-12-16T02:00:00Z");
        assert_eq!(decide(None, due, due + 1), Decision::Settle(due));
        assert_eq!(decide(Some(due), due, due + 1), Decision::Wait);
        let earlier = due - 86_400_000;
        assert_eq!(decide(Some(earlier), due, due), Decision::Check(due));
        assert_eq!(
            decide(Some(earlier), due, due + LATE_BOUND_MS),
            Decision::Check(due)
        );
        assert_eq!(
            decide(Some(earlier), due, due + LATE_BOUND_MS + 1),
            Decision::Settle(due)
        );
        // Several missed days make one decision, for the latest.
        assert_eq!(
            decide(Some(earlier - 5 * 86_400_000), due, due + 60_000),
            Decision::Check(due)
        );
    }

    #[test]
    fn the_minimum_gap_holds_from_a_checks_start_or_end_for_ten_minutes() {
        let now = ms("2026-12-17T09:00:00Z");
        assert_eq!(MIN_GAP_MS, 600_000);
        assert!(!within_gap(None, now));
        assert!(within_gap(Some(now), now));
        assert!(within_gap(Some(now - MIN_GAP_MS + 1), now));
        assert!(!within_gap(Some(now - MIN_GAP_MS), now));
        // An instant ahead of the clock, as after the clock was set back, holds nothing.
        assert!(!within_gap(Some(now + 1), now));
    }

    fn failed_at(reason: UpdateOutcome, at_ms: i64) -> Kept {
        Kept {
            last_check: Some(KeptCheck {
                at_ms,
                outcome: reason,
            }),
            failure: Some(KeptFailure {
                reason,
                version: None,
                at_ms,
            }),
            ..Kept::default()
        }
    }

    #[test]
    fn a_check_the_opening_asks_for_keeps_the_gap_and_leaves_an_install_failure() {
        let now = ms("2026-12-17T09:00:00Z");
        // Nothing kept: it checks.
        assert_eq!(unasked_refusal(&Kept::default(), None, now), None);
        // A check that ended within the gap holds it, whatever it ended with.
        for outcome in [UpdateOutcome::UpToDate, UpdateOutcome::NetworkUnreachable] {
            let kept = failed_at(outcome, now - MIN_GAP_MS + 1);
            assert_eq!(
                unasked_refusal(&kept, None, now),
                Some(CheckRefusal::CheckedRecently),
                "{outcome}"
            );
            let kept = failed_at(outcome, now - MIN_GAP_MS);
            assert_eq!(unasked_refusal(&kept, None, now), None, "{outcome}");
        }
        // So does one this runtime started that recorded no end.
        assert_eq!(
            unasked_refusal(&Kept::default(), Some(now - 60_000), now),
            Some(CheckRefusal::CheckedRecently)
        );
        assert_eq!(
            unasked_refusal(&Kept::default(), Some(now - MIN_GAP_MS), now),
            None
        );
        // An install's failure waits for the person, long after the gap.
        for reason in [
            UpdateOutcome::InstallFailed,
            UpdateOutcome::InstallRolledBack,
        ] {
            let kept = Kept {
                failure: Some(KeptFailure {
                    reason,
                    version: Some("1.2.5".to_owned()),
                    at_ms: now - 86_400_000,
                }),
                ..Kept::default()
            };
            assert_eq!(
                unasked_refusal(&kept, None, now),
                Some(CheckRefusal::InstallFailure),
                "{reason}"
            );
        }
    }

    #[test]
    fn the_start_checks_again_only_while_a_checks_failure_is_kept_past_the_gap() {
        let now = ms("2026-12-17T09:00:00Z");
        let hours_ago = now - 6 * 3_600_000;
        assert!(start_check_due(
            &failed_at(UpdateOutcome::NetworkUnreachable, hours_ago),
            None,
            now
        ));
        // No failure, or one that ended well, leaves the start to the daily check.
        assert!(!start_check_due(&Kept::default(), None, now));
        let mut ended_well = failed_at(UpdateOutcome::UpToDate, hours_ago);
        ended_well.failure = None;
        assert!(!start_check_due(&ended_well, None, now));
        // A runtime started again within the gap doesn't check again.
        assert!(!start_check_due(
            &failed_at(UpdateOutcome::NetworkUnreachable, now - 60_000),
            None,
            now
        ));
        assert!(!start_check_due(
            &failed_at(UpdateOutcome::NetworkUnreachable, hours_ago),
            Some(now - 60_000),
            now
        ));
        // An install's failure isn't a check's.
        assert!(!start_check_due(
            &failed_at(UpdateOutcome::InstallRolledBack, hours_ago),
            None,
            now
        ));
    }

    #[test]
    fn only_a_well_formed_outcome_from_the_closed_set_is_read() {
        assert_eq!(
            read_outcome(br#"{"outcome":"staged","version":"1.2.3"}"#),
            Outcome {
                outcome: UpdateOutcome::Staged,
                version: Some("1.2.3".to_owned()),
            }
        );
        assert_eq!(
            read_outcome(br#"{"outcome":"hash_mismatch","version":"1.2.3"}"#).outcome,
            UpdateOutcome::HashMismatch
        );
        for bad in [
            &b"not json"[..],
            br#"{"outcome":"anything"}"#,
            br#"{"outcome":"staged","version":null}"#,
            br#"{"outcome":"staged","version":"1.2"}"#,
            br#"{"outcome":"staged","version":"01.2.3"}"#,
            br#"{"outcome":"timed_out","version":null}"#,
            br#"{"outcome":"verification_failed","version":"1.2.3"}"#,
            br#"{"outcome":"install_rolled_back","version":"1.2.3"}"#,
            br#"{"outcome":"up_to_date","version":null,"note":"x"}"#,
        ] {
            assert_eq!(
                read_outcome(bad).outcome,
                UpdateOutcome::ScriptFailed,
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(is_later("0.10.0", "0.9.9"));
        assert!(is_later("1.0.0", "0.99.99"));
        assert!(!is_later("0.9.0", "0.9.0"));
        assert!(!is_later("0.8.9", "0.9.0"));
        assert!(!is_later("v0.10.0", "0.9.0"));
    }

    #[test]
    fn a_check_keeps_a_failure_until_one_ends_well_and_an_install_settles_it() {
        let mut kept = Kept::default();
        let failed = Outcome {
            outcome: UpdateOutcome::NetworkUnreachable,
            version: None,
        };
        kept.checked(1, &failed);
        assert_eq!(
            kept.failure.as_ref().unwrap().reason,
            UpdateOutcome::NetworkUnreachable
        );
        let staged = Outcome {
            outcome: UpdateOutcome::Staged,
            version: Some("1.2.4".to_owned()),
        };
        kept.checked(2, &staged);
        assert_eq!(kept.failure, None);
        assert_eq!(kept.staged.as_deref(), Some("1.2.4"));
        kept.installed(
            3,
            &Install::Installed {
                from: "1.2.3".to_owned(),
                to: "1.2.4".to_owned(),
            },
            "1.2.4",
        );
        assert_eq!(kept.staged, None);
        assert_eq!(kept.failure, None);
        kept.staged = Some("1.2.5".to_owned());
        kept.installed(
            4,
            &Install::RolledBack {
                to: "1.2.5".to_owned(),
            },
            "1.2.4",
        );
        assert_eq!(kept.skip_version.as_deref(), Some("1.2.5"));
        assert_eq!(kept.staged, None);
        assert_eq!(
            kept.failure.as_ref().unwrap().reason,
            UpdateOutcome::InstallRolledBack
        );
        kept.installed(
            5,
            &Install::NotUpdated {
                to: "1.2.6".to_owned(),
            },
            "1.2.4",
        );
        assert_eq!(
            kept.failure.as_ref().unwrap().reason,
            UpdateOutcome::InstallFailed
        );
    }

    #[test]
    fn an_install_outcome_is_read_only_when_well_formed() {
        assert_eq!(
            read_install(br#"{"outcome":"installed","from":"0.9.0","to":"0.9.1"}"#),
            Some(Install::Installed {
                from: "0.9.0".to_owned(),
                to: "0.9.1".to_owned()
            })
        );
        assert_eq!(
            read_install(br#"{"outcome":"rolled_back","from":"0.9.0","to":"0.9.1"}"#),
            Some(Install::RolledBack {
                to: "0.9.1".to_owned()
            })
        );
        assert_eq!(
            read_install(br#"{"outcome":"done","from":"0.9.0","to":"0.9.1"}"#),
            None
        );
        assert_eq!(
            read_install(br#"{"outcome":"installed","from":"0.9.0","to":"x"}"#),
            None
        );
    }

    #[test]
    fn only_an_installed_runtime_helper_names_its_bundle() {
        let home = Path::new("/Users/someone");
        let helper =
            "Contents/Library/LoginItems/OvercoilRuntime.app/Contents/MacOS/OvercoilRuntime";
        assert_eq!(
            installed_bundle(&home.join("Applications/Overcoil.app").join(helper), home),
            Some(home.join("Applications/Overcoil.app"))
        );
        assert_eq!(
            installed_bundle(&Path::new("/Applications/Overcoil.app").join(helper), home),
            Some(PathBuf::from("/Applications/Overcoil.app"))
        );
        assert_eq!(
            installed_bundle(&Path::new("/tmp/build/Overcoil.app").join(helper), home),
            None
        );
        assert_eq!(
            installed_bundle(
                Path::new("/Users/someone/target/debug/overcoil-runtime"),
                home
            ),
            None
        );
    }
}
