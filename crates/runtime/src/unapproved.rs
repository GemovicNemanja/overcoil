//! Runs without approval (`spec/policy/approval.md`, commands that need no approval,
//! `spec/decisions/0025-start-runs-without-approval-disclaimed-from-outside-the-bundle.md`,
//! `spec/decisions/0028-give-each-command-its-own-privacy-identity.md` and
//! `spec/decisions/0065-sign-each-commands-bundle-ad-hoc.md`).
//!
//! A low-risk command needs no approval unless a stricter setting in force says otherwise, and a
//! high-risk one always does (`spec/policy/eligibility.md`), read from its file, the runtime's
//! records and the run's prepared invocation, and never from what a client says. [`Needs`] holds
//! the settings in force, [`command_needs_approval`] and [`fixed_by_file`] read the file, and the
//! gates read the prepared invocation ([`crate::gates`]). Such a run gets the saved secrets, the
//! profiles and the protected locations its file names. One whose file fixes a protected location,
//! or whose program lies in Overcoil's bundle, starts under Overcoil's responsibility, as an
//! approved run does. Every other one is started with its responsibility disclaimed, from a
//! program outside every bundle Overcoil's team signed, so macOS's privacy checks judge it as
//! itself and Overcoil's Full Disk Access reaches none of it; a Bash run then starts from its
//! command's own bundle, so a grant the person gives one command's runs reaches no other
//! command's.
//!
//! The platform calls are behind [`Platform`]: the binaries take the platform's from
//! `crate::platform::unapproved`, which is none where the disclaim can't be set, and then no run
//! is ever started without approval. A test substitutes one of its own.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use overcoil_catalogue::{Catalogue, Entry};
use overcoil_engine::locations::{self, Location, Placed, Protection};
use overcoil_engine::paths;
use overcoil_engine::process::DisclaimedSpawn;
use overcoil_format::v2::{self, Kind};
use overcoil_format::{ArgvElement, Command, Cwd, EnvValue, Parameter, Risk, Runner};
use overcoil_protocol::envelope::{NextStep, ProtocolError};
use overcoil_protocol::ops::{Capability, CatalogueState, ClientKind};
use overcoil_store::chain::{ChainRecord, StoreError};
use overcoil_store::invocation::Responsibility;
use overcoil_store::open::Store;
use serde_json::json;

use crate::chain::ChainView;
use crate::error;
use crate::gates::NamedBy;
use crate::runtime_log::{Failure, RuntimeLog, UnapprovedBundle};
use crate::server::Shared;
use crate::settings_file::resolve::Context;
use crate::settings_file::safety::{in_force_bool, retired_in_force};

/// What a sound signature says about the code it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub identifier: Option<String>,
    /// The team whose certificate signed it, none for an ad-hoc signature.
    pub team: Option<String>,
    /// The code directory hash, which names exactly these signed bytes.
    pub code_directory_hash: Vec<u8>,
}

/// The platform's part of a run without approval.
pub trait Platform: Send + Sync {
    /// Starts a run disclaimed.
    fn spawner(&self) -> Arc<dyn DisclaimedSpawn>;
    /// The code directory hash of the program at `path`, or none when it has none or its
    /// signature can't be read.
    fn code_directory_hash(&self, path: &Path) -> Option<Vec<u8>>;
    /// Whether the application bundle at `bundle` is signed by Overcoil's team. A bundle whose
    /// signature can't be read, or a runtime that can't tell its own team, answers true, so a
    /// bundle no check could judge counts as Overcoil's.
    fn signed_by_own_team(&self, bundle: &Path) -> bool;
    /// The signature of the program or bundle at `path`, once it holds for everything it covers:
    /// the program's every page and, for a bundle, its `Info.plist` and that nothing was added.
    /// None for code that is unsigned or changed, and for a bundle whose program was signed on its
    /// own, which macOS judges damaged (decision 0056). It starts nothing.
    fn verified_signature(&self, path: &Path) -> Option<Signature>;
    /// Signs the bundle at `bundle` as a whole under `identifier`, ad hoc, in place of the
    /// signature its program carries, so the same bytes and identifier give the same code
    /// directory hash. It uses no key and starts nothing in the bundle.
    fn sign_bundle(&self, bundle: &Path, identifier: &str) -> Result<(), String>;
    /// Removes the privacy records macOS keeps for the bundle at `bundle`, whose identifier is
    /// `identifier`: the bundle registered with LaunchServices, every service reset for the
    /// identifier, and the bundle registered no more.
    fn forget(&self, bundle: &Path, identifier: &str) -> Result<(), String>;
    /// What macOS would answer `program`, started as a run without approval starts it, from `/`
    /// with the environment `env`, for each of [`crate::privacy::SERVICES`], asked by the probe
    /// program without a dialog or a record (`runtime.privacy_grants`). An error says it can't
    /// tell: the probe program isn't there, the call is missing, or the probe didn't start.
    fn preflight(
        &self,
        program: &Path,
        env: &BTreeMap<String, String>,
    ) -> Result<crate::privacy::Answers, String>;
}

/// The copy of the bundled Bash's executable a command's bundle is made from, under the support
/// directory (`spec/storage/layout.md`).
pub fn copy_path(support: &Path) -> PathBuf {
    support
        .join("bash")
        .join(overcoil_engine::bash::EXECUTABLE_NAME)
}

/// The folder each command's bundle lies in, `<support>/bash/commands`.
pub fn bundles_path(support: &Path) -> PathBuf {
    support.join("bash").join("commands")
}

/// The folder under [`bundles_path`] a bundle waits in while the privacy records macOS keeps for
/// it are removed, and stays in while they can't be.
const REMOVING: &str = ".removing";

/// The folder under [`bundles_path`] a bundle is made and signed in, before it is renamed into its
/// place. It holds nothing between two signings.
const SIGNING: &str = ".signing";

/// The command id of the bundle signed to learn whether this Mac can sign one: the nil UUID, which
/// names no command. It is removed once its signature is checked, and nothing starts it.
const TRIAL_ID: &str = "00000000-0000-0000-0000-000000000000";

/// What the last signing of a bundle came to: none tried yet, one whose signature held, or a
/// failure.
const UNTRIED: u8 = 0;
const SIGNS: u8 = 1;
const FAILED: u8 = 2;

/// What every command bundle's identifier starts with; the command id follows.
pub const IDENTIFIER_PREFIX: &str = "dev.overcoil.run.";

/// The identifier of a command's bundle, by which macOS keeps the privacy grants of its runs
/// without approval.
pub fn bundle_identifier(command_id: &str) -> String {
    format!("{IDENTIFIER_PREFIX}{command_id}")
}

/// The program inside a command's bundle, the bundled Bash signed again with the bundle.
const BUNDLE_PROGRAM: [&str; 3] = ["Contents", "MacOS", overcoil_engine::bash::EXECUTABLE_NAME];

/// The `Info.plist` of the bundle of the command `command_id` whose `name` is `name`: its
/// identifier, its executable, the command's name as the bundle's name and display name, and
/// `LSBackgroundOnly`, so nothing shows it in the Dock.
pub fn info_plist(command_id: &str, name: &str) -> String {
    let identifier = escape(&bundle_identifier(command_id));
    let name = escape(name);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
\t<key>CFBundleIdentifier</key>\n\t<string>{identifier}</string>\n\
\t<key>CFBundleExecutable</key>\n\t<string>{executable}</string>\n\
\t<key>CFBundleName</key>\n\t<string>{name}</string>\n\
\t<key>CFBundleDisplayName</key>\n\t<string>{name}</string>\n\
\t<key>CFBundlePackageType</key>\n\t<string>APPL</string>\n\
\t<key>CFBundleInfoDictionaryVersion</key>\n\t<string>6.0</string>\n\
\t<key>LSBackgroundOnly</key>\n\t<true/>\n\
</dict>\n\
</plist>\n",
        executable = overcoil_engine::bash::EXECUTABLE_NAME,
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The command name the `Info.plist` bytes `bytes` of the bundle of `command_id` carry, when they
/// are exactly what [`info_plist`] writes for that command and some name; none otherwise. Only
/// such a file names the bundle `dev.overcoil.run.<command id>` for certain.
pub fn plist_name(bytes: &[u8], command_id: &str) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let marker = "<key>CFBundleName</key>\n\t<string>";
    let start = text.find(marker)? + marker.len();
    let end = start + text.get(start..)?.find("</string>")?;
    let name = unescape(text.get(start..end)?);
    (info_plist(command_id, &name) == text).then_some(name)
}

/// What a runtime that can start runs without approval holds: the platform's calls, the bundled
/// Bash, the copy of it each command's bundle is made from, and the folder of those bundles.
pub struct Starter {
    platform: Arc<dyn Platform>,
    /// The bundled Bash's executable, none when the runtime serves without one.
    bundled: Option<PathBuf>,
    /// `<support>/bash/bash`.
    copy: PathBuf,
    /// `<support>/bash/commands`.
    bundles: PathBuf,
    /// Held while the copy or a bundle is checked, written or removed, so two evaluations never
    /// write one at once and a run never starts from a bundle being removed.
    writing: Mutex<()>,
    /// Where a copy or bundle that can't be written is logged.
    log: RuntimeLog,
    /// What each command's bundle must be, by command id: worked out by making and signing it
    /// afresh once in the runtime's life, and again when its name or the bundled Bash changes. A
    /// signature on disk is never its own proof, since any process of the person's can sign ad hoc.
    expected: Mutex<BTreeMap<String, Expected>>,
    /// Whether the last bundle signed was one macOS can start ([`UNTRIED`], [`SIGNS`],
    /// [`FAILED`]).
    signing: AtomicU8,
}

/// The bundle a command starts from, as the runtime last made it.
struct Expected {
    /// The command's name in its `Info.plist`.
    name: String,
    /// The code directory hash of the bundled Bash it was made from.
    bash: Vec<u8>,
    /// The code directory hash of the signed bundle.
    signed: Vec<u8>,
}

impl std::fmt::Debug for Starter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Starter")
            .field("bundled", &self.bundled)
            .field("copy", &self.copy)
            .field("bundles", &self.bundles)
            .finish_non_exhaustive()
    }
}

impl Starter {
    /// The starter for a runtime whose support directory is `support` and whose bundled Bash
    /// directory is `bash_dir`. It writes the copy when it is absent or its bytes differ from the
    /// bundle's; a copy it can't write leaves a `bash` block needing approval until it can.
    pub fn new(platform: Arc<dyn Platform>, support: &Path, bash_dir: Option<&Path>) -> Self {
        Self::logging(platform, support, bash_dir, RuntimeLog::disabled())
    }

    /// [`Self::new`], logging to `log` each copy or bundle it can't write and each earlier
    /// bundle whose privacy records it can't remove.
    pub fn logging(
        platform: Arc<dyn Platform>,
        support: &Path,
        bash_dir: Option<&Path>,
        log: RuntimeLog,
    ) -> Self {
        let starter = Self {
            platform,
            bundled: bash_dir.map(|dir| dir.join(overcoil_engine::bash::EXECUTABLE_NAME)),
            copy: copy_path(support),
            bundles: bundles_path(support),
            writing: Mutex::new(()),
            log,
            expected: Mutex::new(BTreeMap::new()),
            signing: AtomicU8::new(UNTRIED),
        };
        if let Err(error) = starter.write_copy() {
            eprintln!(
                "overcoil-runtime: {} couldn\u{2019}t be written: {error}",
                starter.copy.display()
            );
            starter
                .log
                .failed(Failure::UnapprovedBundle(UnapprovedBundle::BashCopy));
        }
        starter
    }

    /// Starts a run disclaimed.
    pub fn spawner(&self) -> Arc<dyn DisclaimedSpawn> {
        self.platform.spawner()
    }

    /// The copy each command's bundle is made from, once its code directory hash is the bundled Bash's;
    /// it is written again when it isn't, and none answers when it still isn't, or isn't a
    /// regular file of its own. Nothing starts it: a run without approval starts its command's
    /// bundle ([`Self::command_bash`]).
    pub fn bash_copy(&self) -> Option<PathBuf> {
        let wanted = self.wanted()?;
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        self.bash_copy_held(&wanted)
    }

    /// Whether the runtime can't make a command's bundle macOS starts: the last bundle it signed
    /// couldn't be signed, or its signature didn't hold (decision 0065). The first question signs
    /// a trial bundle, which nothing starts, so a listing and the gate agree before any run. While
    /// it holds, runs without approval and probes skip every command's bundle, and every `bash` run
    /// and every `argv` one that starts the bundled Bash needs approval.
    /// False without a bundled Bash, which starts no bundle either.
    pub fn bundles_refused(&self) -> bool {
        if self.bundled.is_none() {
            return false;
        }
        if self.signing.load(Ordering::SeqCst) == UNTRIED {
            let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
            if self.signing.load(Ordering::SeqCst) == UNTRIED {
                self.try_signing_held();
            }
        }
        self.signing.load(Ordering::SeqCst) == FAILED
    }

    /// Signs a trial bundle again after a failure, so a run requested once the cause has passed is
    /// no longer refused. A listing never does, and nothing happens unless the last one failed.
    pub fn retry_signing(&self) {
        if self.bundled.is_some() && self.signing.load(Ordering::SeqCst) == FAILED {
            let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
            self.try_signing_held();
        }
    }

    fn try_signing_held(&self) {
        let signed = self
            .wanted()
            .ok_or_else(|| io::Error::other("the bundled Bash has no readable signature"))
            .and_then(|wanted| {
                self.bash_copy_held(&wanted).ok_or_else(|| {
                    io::Error::other("the copy of the bundled Bash can\u{2019}t be written")
                })?;
                self.sign_afresh_held(TRIAL_ID, TRIAL_ID, &wanted)
            });
        self.clear_signing();
        if let Err(error) = &signed {
            eprintln!(
                "overcoil-runtime: a command\u{2019}s bundle can\u{2019}t be signed, so the bundled Bash runs nothing without approval: {error}"
            );
            self.log
                .failed(Failure::UnapprovedBundle(UnapprovedBundle::Bundle));
        }
        self.signing.store(
            if signed.is_ok() { SIGNS } else { FAILED },
            Ordering::SeqCst,
        );
    }

    /// The bundled Bash's code directory hash, which the copy must have.
    fn wanted(&self) -> Option<Vec<u8>> {
        self.platform.code_directory_hash(self.bundled.as_ref()?)
    }

    fn bash_copy_held(&self, wanted: &[u8]) -> Option<PathBuf> {
        if self.copy_matches(wanted) {
            return Some(self.copy.clone());
        }
        self.write_copy_held().ok()?;
        self.copy_matches(wanted).then(|| self.copy.clone())
    }

    /// The program a run without approval of the command `command_id`, whose name is `name`,
    /// starts in place of the bundled Bash: the one inside the command's own bundle (decisions
    /// 0028 and 0065). The bundle is the one [`info_plist`] and the copy of the bundled Bash make,
    /// signed ad hoc as a whole: one whose signature holds and has the hash the runtime's own
    /// signing gave is kept, so macOS keeps its grants, and any other is replaced whole. None when
    /// it can't be made so, or while an earlier bundle of the command still waits for its privacy
    /// records to be removed: such a run needs approval.
    pub fn command_bash(&self, command_id: &str, name: &str) -> Option<PathBuf> {
        if !is_command_id(command_id) {
            return None;
        }
        self.retry_signing();
        if self.bundles_refused() {
            return None;
        }
        let wanted = self.wanted()?;
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = self.finish_removal_held(command_id) {
            eprintln!(
                "overcoil-runtime: the privacy records of an earlier bundle of {command_id} couldn\u{2019}t be removed, so it runs nothing without approval: {error}"
            );
            self.log
                .failed(Failure::UnapprovedBundle(UnapprovedBundle::EarlierRecords));
            return None;
        }
        self.bash_copy_held(&wanted)?;
        match self.write_bundle_held(command_id, name, &wanted) {
            Ok(program) => Some(program),
            Err(error) => {
                eprintln!(
                    "overcoil-runtime: the bundle of {command_id} couldn\u{2019}t be written: {error}"
                );
                self.log
                    .failed(Failure::UnapprovedBundle(UnapprovedBundle::Bundle));
                None
            }
        }
    }

    /// Makes the bundle of `command_id` the one it should be and answers its program. The copy
    /// holds the bundled Bash.
    fn write_bundle_held(
        &self,
        command_id: &str,
        name: &str,
        wanted: &[u8],
    ) -> io::Result<PathBuf> {
        let bundle = self.bundles.join(format!("{command_id}.app"));
        let program = program_in(&bundle);
        let known = self
            .expected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(command_id)
            .filter(|expected| expected.name == name && expected.bash == wanted)
            .map(|expected| expected.signed.clone());
        if known.is_some_and(|signed| self.holds(&bundle, command_id, name, &signed)) {
            return Ok(program);
        }
        let made = self
            .sign_afresh_held(command_id, name, wanted)
            .and_then(|(staged, signed)| {
                if !self.holds(&bundle, command_id, name, &signed) {
                    // Renamed aside rather than deleted first, so the bundle is replaced at once.
                    if fs::symlink_metadata(&bundle).is_ok() {
                        fs::rename(&bundle, self.bundles.join(SIGNING).join("replaced"))?;
                    }
                    fs::rename(&staged, &bundle)?;
                }
                Ok(signed)
            });
        self.clear_signing();
        let signed = made?;
        if !self.holds(&bundle, command_id, name, &signed) {
            return Err(io::Error::other("the bundle changed while it was written"));
        }
        self.expected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                command_id.to_owned(),
                Expected {
                    name: name.to_owned(),
                    bash: wanted.to_vec(),
                    signed,
                },
            );
        Ok(program)
    }

    /// Makes the bundle of `command_id` under `.signing` and signs it, answering it and its code
    /// directory hash. The bytes signed are ones whose own signature still holds and is the
    /// bundled Bash's, checked on the very file that goes into the bundle, so a changed Bash is
    /// never given a sound signature.
    fn sign_afresh_held(
        &self,
        command_id: &str,
        name: &str,
        wanted: &[u8],
    ) -> io::Result<(PathBuf, Vec<u8>)> {
        private_dir(&self.bundles)?;
        let signing = self.bundles.join(SIGNING);
        if fs::symlink_metadata(&signing).is_ok() {
            remove_any(&signing)?;
        }
        private_dir(&signing)?;
        let bundle = signing.join(format!("{command_id}.app"));
        fs::create_dir_all(bundle.join("Contents").join("MacOS"))?;
        write_new(
            &bundle.join("Contents").join("Info.plist"),
            info_plist(command_id, name).as_bytes(),
            0o644,
        )?;
        // Checked before it lies in the bundle, where macOS would judge it as the bundle.
        let bash = signing.join(overcoil_engine::bash::EXECUTABLE_NAME);
        write_new(&bash, &fs::read(&self.copy)?, 0o755)?;
        if self
            .platform
            .verified_signature(&bash)
            .is_none_or(|signature| signature.code_directory_hash != wanted)
        {
            return Err(io::Error::other("the copy isn\u{2019}t the bundled Bash"));
        }
        fs::rename(&bash, program_in(&bundle))?;
        let signed = self
            .platform
            .sign_bundle(&bundle, &bundle_identifier(command_id))
            .and_then(|()| {
                self.sealed(&bundle, command_id)
                    .ok_or_else(|| "its signature doesn\u{2019}t hold".to_owned())
            });
        match signed {
            Ok(hash) => Ok((bundle, hash)),
            Err(error) => {
                self.signing.store(FAILED, Ordering::SeqCst);
                Err(io::Error::other(error))
            }
        }
    }

    /// Removes what a signing left under `.signing`. What can't be removed stays for the next
    /// signing to remove, which fails while it can't.
    fn clear_signing(&self) {
        let _ = remove_any(&self.bundles.join(SIGNING));
    }

    /// The code directory hash of the bundle at `bundle` once its signature covers all of it, is
    /// ad hoc and names the command `command_id`.
    fn sealed(&self, bundle: &Path, command_id: &str) -> Option<Vec<u8>> {
        let signature = self.platform.verified_signature(bundle)?;
        (signature.team.is_none()
            && signature.identifier.as_deref() == Some(bundle_identifier(command_id).as_str()))
        .then_some(signature.code_directory_hash)
    }

    /// Whether the bundle at `bundle` is the one the runtime makes for `command_id` and `name`,
    /// whose hash is `signed`. A link in place of a folder or a file would start whatever it
    /// names, the bundled Bash included, so none is followed.
    fn holds(&self, bundle: &Path, command_id: &str, name: &str, signed: &[u8]) -> bool {
        let contents = bundle.join("Contents");
        let folder =
            |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir());
        folder(bundle)
            && folder(&contents)
            && folder(&contents.join("MacOS"))
            && fs::symlink_metadata(program_in(bundle)).is_ok_and(|meta| {
                meta.file_type().is_file() && meta.permissions().mode() & 0o100 != 0
            })
            && regular_with(
                &contents.join("Info.plist"),
                info_plist(command_id, name).as_bytes(),
            )
            && self
                .sealed(bundle, command_id)
                .is_some_and(|hash| hash == signed)
    }

    /// Removes the bundle of `command_id` and the privacy records macOS keeps for it, when the
    /// command is archived (decision 0028), so a restored command starts with no grant. The bundle
    /// first moves under `.removing`, where no run starts from it; it is deleted once its records
    /// are removed, and otherwise stays there, and the command's next run without approval tries
    /// again first and needs approval while it fails.
    pub fn remove_bundle(&self, command_id: &str) -> Result<(), String> {
        if !is_command_id(command_id) {
            return Ok(());
        }
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let bundle = self.bundles.join(format!("{command_id}.app"));
        if fs::symlink_metadata(&bundle).is_ok() {
            let pending = self.pending(command_id);
            // A bundle still waiting is tried first; while it waits, the newer one goes at once,
            // since the one waiting keeps its identifier's runs needing approval.
            if self.finish_removal_held(command_id).is_err() {
                remove_any(&bundle).map_err(|error| error.to_string())?;
            } else {
                private_dir(&self.bundles.join(REMOVING)).map_err(|error| error.to_string())?;
                fs::rename(&bundle, &pending).map_err(|error| error.to_string())?;
            }
        }
        self.finish_removal_held(command_id)
    }

    fn pending(&self, command_id: &str) -> PathBuf {
        self.bundles
            .join(REMOVING)
            .join(format!("{command_id}.app"))
    }

    /// Removes the privacy records of the bundle of `command_id` waiting under `.removing`, and
    /// then the bundle. Its `Info.plist` is written again first when it isn't the runtime's, so
    /// LaunchServices registers it under the identifier the records are kept by.
    fn finish_removal_held(&self, command_id: &str) -> Result<(), String> {
        let pending = self.pending(command_id);
        let Ok(meta) = fs::symlink_metadata(&pending) else {
            return Ok(());
        };
        if !meta.is_dir() {
            return fs::remove_file(&pending).map_err(|error| error.to_string());
        }
        let plist = pending.join("Contents").join("Info.plist");
        let ours = fs::read(&plist)
            .ok()
            .is_some_and(|bytes| plist_name(&bytes, command_id).is_some());
        if !ours {
            let contents = pending.join("Contents");
            real_dir(&contents).map_err(|error| error.to_string())?;
            let written = info_plist(command_id, command_id);
            replace(&plist, |temporary| fs::write(temporary, written.as_bytes()))
                .map_err(|error| error.to_string())?;
        }
        self.platform
            .forget(&pending, &bundle_identifier(command_id))?;
        fs::remove_dir_all(&pending).map_err(|error| error.to_string())
    }

    /// The programs a run without approval starts from, as `runtime.privacy_grants` probes them:
    /// the shared copy, then each command's bundle in the order of its id. Each bundle is made
    /// the runtime's first, as before a run, under the name its `Info.plist` carries; one whose
    /// `Info.plist` isn't the runtime's, or that can't be made so, has nothing to start. While
    /// no bundle can be signed ([`Self::bundles_refused`]) the probe lists only the shared copy
    /// and writes and starts no bundle.
    pub fn programs(&self) -> Vec<crate::privacy::Program> {
        let mut programs = Vec::new();
        let Some(wanted) = self.wanted() else {
            return programs;
        };
        let refused = self.bundles_refused();
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(copy) = self.bash_copy_held(&wanted) else {
            return programs;
        };
        programs.push(crate::privacy::Program {
            path: copy.clone(),
            command_id: None,
            start: Some(copy),
        });
        if refused {
            return programs;
        }
        let mut ids: Vec<String> = fs::read_dir(&self.bundles)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let id = name.strip_suffix(".app")?;
                is_command_id(id).then(|| id.to_owned())
            })
            .collect();
        ids.sort();
        for id in ids {
            let bundle = self.bundles.join(format!("{id}.app"));
            let name = fs::read(bundle.join("Contents").join("Info.plist"))
                .ok()
                .and_then(|bytes| plist_name(&bytes, &id));
            let start = name.and_then(|name| self.write_bundle_held(&id, &name, &wanted).ok());
            programs.push(crate::privacy::Program {
                path: bundle,
                command_id: Some(id),
                start,
            });
        }
        programs
    }

    /// What macOS would answer `program` for each service the probe asks about
    /// ([`Platform::preflight`]).
    pub fn preflight(
        &self,
        program: &Path,
        env: &BTreeMap<String, String>,
    ) -> Result<crate::privacy::Answers, String> {
        self.platform.preflight(program, env)
    }

    fn copy_matches(&self, wanted: &[u8]) -> bool {
        // A link would start whatever it names, the bundle's own Bash included, and a copy with a
        // changed page still reads the bundled Bash's hash, so its signature must hold too.
        let regular = fs::symlink_metadata(&self.copy).is_ok_and(|meta| meta.file_type().is_file());
        regular
            && self
                .platform
                .verified_signature(&self.copy)
                .is_some_and(|signature| signature.code_directory_hash == wanted)
    }

    fn write_copy(&self) -> io::Result<()> {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        self.write_copy_held()
    }

    /// Writes the bundled Bash's bytes beside the copy and renames them into place, when the copy
    /// is absent or its bytes differ. A fresh file carries no extended attribute, so nothing the
    /// bundle's file carries, such as a quarantine mark, follows it.
    fn write_copy_held(&self) -> io::Result<()> {
        let Some(bundled) = &self.bundled else {
            return Ok(());
        };
        let dir = self
            .copy
            .parent()
            .ok_or_else(|| io::Error::other("the copy has no folder"))?;
        match fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
        {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let bytes = fs::read(bundled)?;
        let unchanged = fs::symlink_metadata(&self.copy)
            .is_ok_and(|meta| meta.file_type().is_file())
            && fs::read(&self.copy).is_ok_and(|current| current == bytes);
        if unchanged {
            return Ok(());
        }
        let mut suffix = [0u8; 8];
        crate::platform::random_bytes(&mut suffix)?;
        let temporary = dir.join(format!(".bash.{}", hex(&suffix)));
        let written = (|| {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o755)
                .open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::set_permissions(&temporary, fs::Permissions::from_mode(0o755))?;
            fs::rename(&temporary, &self.copy)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written
    }

    /// Whether `resolved`, a path with its links resolved, is the bundled Bash's executable,
    /// which a run without approval starts as the copy.
    pub fn is_bundled_bash(&self, resolved: &Path) -> bool {
        self.bundled.as_ref().is_some_and(|bundled| {
            fs::canonicalize(bundled).is_ok_and(|bundled| bundled == resolved)
        })
    }

    /// Where the program a run of `command_id` starts from `executable` lies: the executable with
    /// its links resolved, and the interpreter its `#!` line names, taken against `cwd`. macOS
    /// judges a disclaimed process by the bundle holding the program it starts as, so one inside
    /// a bundle Overcoil's team signed would carry its Full Disk Access anyway, and one inside
    /// another command's would run with that command's privacy grants (decisions 0025 and 0028).
    /// Such a run starts under Overcoil's responsibility instead, and says so. An interpreter
    /// that is the bundled Bash lies in Overcoil's bundle like any other. Nothing inside a
    /// protected location `protection` holds in force is read, unless `may_read` says the run
    /// starts with Overcoil's access to it.
    pub fn program(
        &self,
        command_id: &str,
        executable: &Path,
        protection: &Protection,
        cwd: &Path,
        may_read: bool,
    ) -> Program {
        let resolved = match locations::place(executable, protection) {
            Err(_) => return Program::Unreadable,
            Ok(Placed {
                location: Some(location),
                ..
            }) if !may_read => return Program::Protected(location),
            Ok(placed) if placed.location.is_some() => match fs::canonicalize(&placed.path) {
                Ok(path) => path,
                Err(_) => return Program::Unreadable,
            },
            Ok(placed) => placed.path,
        };
        if self.is_bundled_bash(&resolved) {
            return Program::BundledBash;
        }
        let interpreter = match interpreter(&resolved, cwd) {
            Err(_) => return Program::Unreadable,
            Ok(None) => None,
            Ok(Some(named)) => match locations::place(&named, protection) {
                Err(_) => return Program::Unreadable,
                Ok(Placed {
                    location: Some(location),
                    ..
                }) if !may_read => return Program::Protected(location),
                Ok(placed) => Some(fs::canonicalize(&placed.path).unwrap_or(placed.path)),
            },
        };
        let any = |inside: &dyn Fn(&Path) -> bool| {
            inside(&resolved) || interpreter.as_deref().is_some_and(inside)
        };
        if any(&|path| self.in_apart_bundle(path)) {
            Program::Apart
        } else if any(&|path| self.in_unstartable_bundle(path)) {
            Program::Refused
        } else if any(&|path| self.in_other_bundle(command_id, path)) {
            Program::OtherCommand
        } else if any(&|path| self.in_own_bundle(path)) {
            Program::Overcoil
        } else {
            Program::Outside
        }
    }

    /// Whether the resolved path `path` lies in a bundle waiting under `.removing`, or being made
    /// under `.signing`, which no run starts from.
    fn in_apart_bundle(&self, path: &Path) -> bool {
        self.containing_bundle(path)
            .is_some_and(|found| found.apart)
    }

    /// Whether the resolved path `path` lies inside a command's bundle macOS may refuse to
    /// start, its own or another's: one whose ad-hoc signature doesn't cover all of it, or any
    /// while the runtime can sign none ([`Self::bundles_refused`]). A release before decision 0065 left
    /// bundles around the bundled Bash's own signature, and starting one raises the damaged dialog
    /// (decision 0056).
    fn in_unstartable_bundle(&self, path: &Path) -> bool {
        self.containing_bundle(path).is_some_and(|found| {
            let sealed = found
                .name
                .strip_suffix(".app")
                .filter(|id| is_command_id(id))
                .is_some_and(|id| self.sealed(found.path, id).is_some());
            !sealed || self.bundles_refused()
        })
    }

    /// Whether the resolved path `path` lies inside a bundle of `<support>/bash/commands` other
    /// than `command_id`'s own, or inside one under its `.removing` or `.signing` folder.
    pub fn in_other_bundle(&self, command_id: &str, path: &Path) -> bool {
        self.containing_bundle(path)
            .is_some_and(|found| found.apart || found.name != format!("{command_id}.app"))
    }

    /// The bundle of `<support>/bash/commands`, or of its `.removing` or `.signing` folder, the
    /// resolved path `path` lies inside.
    fn containing_bundle<'a>(&self, path: &'a Path) -> Option<Containing<'a>> {
        let bundles = fs::canonicalize(&self.bundles).ok()?;
        path.ancestors().skip(1).find_map(|ancestor| {
            let name = ancestor.file_name()?.to_str()?;
            if !name.to_ascii_lowercase().ends_with(".app") {
                return None;
            }
            let parent = ancestor.parent()?;
            // A case-insensitive volume can resolve another spelling of the commands directory.
            let canonical = fs::canonicalize(parent).ok();
            let parent = canonical.as_deref().unwrap_or(parent);
            let apart = [REMOVING, SIGNING]
                .iter()
                .any(|folder| parent == bundles.join(folder));
            (apart || parent == bundles).then_some(Containing {
                path: ancestor,
                name,
                apart,
            })
        })
    }

    /// Whether `path` lies inside an application bundle Overcoil's team signed: any folder above
    /// it named `<something>.app` whose signature names the team.
    pub fn in_own_bundle(&self, path: &Path) -> bool {
        path.ancestors().skip(1).any(|ancestor| {
            ancestor
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.len() > ".app".len() && name.to_ascii_lowercase().ends_with(".app")
                })
                && self.platform.signed_by_own_team(ancestor)
                && !self.is_command_bundle(ancestor)
        })
    }

    /// Whether `bundle` is a command's own bundle: `<support>/bash/commands/<command id>.app`
    /// whose `Info.plist` is the one the runtime writes. macOS names it by the command's
    /// identifier, never by Overcoil's, so it isn't one of Overcoil's own bundles (decision
    /// 0029), even for a runtime that can't tell its own team from none.
    fn is_command_bundle(&self, bundle: &Path) -> bool {
        let Some(id) = bundle
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".app"))
            .filter(|id| is_command_id(id))
        else {
            return false;
        };
        let in_folder = bundle.parent().is_some_and(|parent| {
            fs::canonicalize(&self.bundles)
                .is_ok_and(|bundles| fs::canonicalize(parent).is_ok_and(|parent| parent == bundles))
        });
        in_folder
            && fs::read(bundle.join("Contents").join("Info.plist"))
                .is_ok_and(|bytes| plist_name(&bytes, id).is_some())
    }
}

/// The command's bundle a path lies in.
struct Containing<'a> {
    path: &'a Path,
    /// Its folder's name, `<command id>.app` for one the runtime makes.
    name: &'a str,
    /// Whether it lies under `.removing` or `.signing`, where no run starts.
    apart: bool,
}

/// The program of the command's bundle at `bundle`.
fn program_in(bundle: &Path) -> PathBuf {
    BUNDLE_PROGRAM
        .iter()
        .fold(bundle.to_path_buf(), |path, part| path.join(part))
}

/// Writes `bytes` to a new file at `path` with the mode `mode`. A fresh file carries no extended
/// attribute of the file the bytes were read from.
fn write_new(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?
        .write_all(bytes)?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

/// Whether `text` is a command id: a lowercase UUID (`spec/format/frontmatter.schema.json`), so
/// it names one folder and nothing outside it.
fn is_command_id(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|group| {
            group
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Makes `dir` and its parents, `dir` itself with mode `0700`, when it doesn't exist.
fn private_dir(dir: &Path) -> io::Result<()> {
    match fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Makes `dir` a directory of its own: a link or a file in its place is removed first, so
/// nothing written below it lands where a link points.
fn real_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => fs::remove_file(dir)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::create_dir(dir)
}

/// Removes whatever is at `path`: a directory with everything in it, or a file or link.
fn remove_any(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Whether `path` is a regular file of its own holding exactly `bytes`.
fn regular_with(path: &Path, bytes: &[u8]) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
        && fs::read(path).is_ok_and(|current| current == bytes)
}

/// Writes a file beside `path` with `write` and renames it into place; the file written is
/// removed when either fails.
fn replace(path: &Path, write: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("the file has no folder"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("the file has no name"))?
        .to_string_lossy();
    let mut suffix = [0u8; 8];
    crate::platform::random_bytes(&mut suffix)?;
    let temporary = dir.join(format!(".{name}.{}", hex(&suffix)));
    let written = write(&temporary).and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The safety key that decides whether low-risk work that uses a saved secret, a profile or a
/// protected location needs approval: the person's one choice about the rule.
pub const NEEDED_WHEN_ACCESS: &str = "approval.needed_when.access";
/// The safety key that decides whether a saved secret reference needs approval (condition 1).
pub const NEEDED_WHEN_SECRET: &str = "approval.needed_when.secret";
/// The safety key that decides whether having a schedule needs approval (condition 3).
pub const NEEDED_WHEN_SCHEDULE: &str = "approval.needed_when.schedule";
/// The safety key that decides whether being on a button needs approval (condition 4).
pub const NEEDED_WHEN_BUTTON: &str = "approval.needed_when.button";
/// The retired safety key that decides whether the earlier word `risk: confirm` needs approval as
/// `high` does: no longer offered, and a value signed for it stands.
pub const NEEDED_WHEN_RISK_CONFIRM: &str = "approval.needed_when.risk_confirm";
/// The safety key that makes every command need approval.
pub const NEEDED_WHEN_ALWAYS: &str = "approval.needed_when.always";
/// How the name of every key above starts, and of any other that makes low-risk work need approval.
pub const NEEDED_WHEN: &str = "approval.needed_when.";
/// The safety key that decides whether a declined version is refused where it would otherwise
/// need no approval.
pub const DECLINE_BLOCKS: &str = "approval.decline_blocks_runs_without_approval";

/// What the approval keys in force decide of the conditions for one command and one requester
/// (`spec/policy/approval.md`, the approval settings): each read from the chain records the
/// deciding transaction verified, as their latest `setting_change` records or their defaults,
/// never from the settings file. The defaults are the rule as it stands without a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Needs {
    /// A saved secret, a profile and a fixed protected location need approval (conditions 1, 2
    /// and 6).
    pub access: bool,
    /// A saved secret reference needs approval (condition 1).
    pub secret: bool,
    /// Having a schedule needs approval (condition 3).
    pub schedule: bool,
    /// A button the command is on, and a request from a button, needs approval (condition 4).
    pub button: bool,
    /// The earlier word `risk: confirm` needs approval, as `high` always does (condition 7).
    pub risk_confirm: bool,
    /// Every command needs approval, whatever its risk and whatever it uses.
    pub always: bool,
    /// A version the person declined never runs without approval.
    pub decline_blocks: bool,
}

impl Needs {
    /// The values in force for `command_id` in the folder named `folder`, for a run `principal`
    /// requests: a principal with an enrollment is the client scope named by its enrollment's
    /// name, and none, or one without an enrollment, as the app's, is no client's. A key the chain
    /// can't answer reads as its strictest value, so nothing it holds loosens by default. While
    /// the settings file isn't `settled` the rules an earlier release enforced hold as well.
    pub fn in_force(
        chain: &ChainView<'_>,
        command_id: &str,
        folder: Option<&str>,
        principal: Option<&str>,
        settled: bool,
    ) -> Self {
        let client = principal
            .and_then(|principal| chain.enrollment(principal))
            .map(|enrollment| enrollment.payload.name);
        let context = Context {
            command: Some(command_id),
            folder,
            client: client.as_deref(),
            schedule: None,
        };
        let read = |key: &str| in_force_bool(chain.records(), key, &context).unwrap_or(true);
        Self {
            access: !settled || read(NEEDED_WHEN_ACCESS),
            secret: !settled || read(NEEDED_WHEN_SECRET),
            schedule: !settled || read(NEEDED_WHEN_SCHEDULE),
            button: !settled || read(NEEDED_WHEN_BUTTON),
            risk_confirm: retired_in_force(chain.records(), NEEDED_WHEN_RISK_CONFIRM, &context),
            always: read(NEEDED_WHEN_ALWAYS),
            decline_blocks: read(DECLINE_BLOCKS),
        }
    }

    /// [`Needs::in_force`] for a catalogue entry's command, in its own folder.
    pub fn of_entry(
        chain: &ChainView<'_>,
        entry: &Entry,
        principal: Option<&str>,
        unapproved: &Unapproved<'_>,
    ) -> Self {
        Self::in_force(
            chain,
            entry.id.as_deref().unwrap_or_default(),
            Some(&entry.root.name),
            principal,
            unapproved.settled,
        )
    }
}

/// What the gates read of a run without approval beyond their own facts.
#[derive(Clone, Copy)]
pub struct Unapproved<'a> {
    pub starter: &'a Starter,
    /// Every command the Raycast export manifest has a row for, read with the chain.
    pub exported: &'a BTreeSet<String>,
    /// Every command a Stream Deck key record names, read with the chain.
    pub keyed: &'a BTreeSet<String>,
    /// Every command and version a rejection note is on, by full-file and by content revision:
    /// the versions the person declined, which never run without approval.
    pub declined: &'a BTreeSet<(String, String)>,
    /// Whether every stricter value the settings file states is on the chain
    /// (`crate::settings_file::upgrade`). While it isn't, the earlier rules hold.
    pub settled: bool,
}

/// A borrowed [`Read`]: what the gates read of a run without approval besides the chain, and the
/// protected locations in force, where the paths a file fixes are placed.
#[derive(Clone, Copy)]
pub(crate) struct WithoutApproval<'a> {
    pub unapproved: Unapproved<'a>,
    pub protection: &'a Protection,
}

/// Whether the version a catalogue entry holds runs without approval, for a requester that is no
/// client's and no button's: it needs none, the person withdrew no approval of it, and its root
/// is registered.
pub(crate) fn runs_without_approval(
    entry: &Entry,
    chain: &ChainView<'_>,
    facts: &WithoutApproval<'_>,
) -> bool {
    chain.root(&entry.root.root_id).is_some()
        && !withdrawn(
            chain,
            entry.id.as_deref().unwrap_or_default(),
            entry.executable_digest.as_deref(),
        )
        && needs_approval(entry, chain, Some((&facts.unapproved, facts.protection))) == Some(false)
}

/// [`runs_without_approval`] for a child of a flow without approval: the buttons a sub-flow is on
/// aren't read, since a button names the flow above it (`spec/policy/flows.md`, a flow without
/// approval).
pub(crate) fn child_runs_without_approval(
    entry: &Entry,
    chain: &ChainView<'_>,
    facts: &WithoutApproval<'_>,
) -> bool {
    if entry.flow().is_none() {
        return runs_without_approval(entry, chain, facts);
    }
    let none = BTreeSet::new();
    let mut entry = entry.clone();
    if let Some(flow) = entry.version_2.as_mut() {
        flow.frontmatter.buttons = None;
    }
    let facts = WithoutApproval {
        unapproved: Unapproved {
            exported: &none,
            keyed: &none,
            ..facts.unapproved
        },
        ..*facts
    };
    runs_without_approval(&entry, chain, &facts)
}

/// What the conditions of a run without approval read, taken from the store in one hold, for a
/// reading that evaluates no run: a listing, a schedule's standing, a flow's verdict.
pub(crate) struct Read {
    starter: Arc<Starter>,
    exported: BTreeSet<String>,
    keyed: BTreeSet<String>,
    declined: BTreeSet<(String, String)>,
    settled: bool,
    protection: Protection,
}

impl Read {
    /// The facts now, with the records already read; none for a runtime that can't start a run
    /// disclaimed, where every command needs approval.
    pub fn of(
        shared: &Shared,
        store: &Store,
        records: &[ChainRecord],
    ) -> Result<Option<Self>, StoreError> {
        let Some(starter) = shared.unapproved.clone() else {
            return Ok(None);
        };
        Ok(Some(Self {
            starter,
            exported: store.exported_commands()?,
            keyed: store.keyed_commands()?,
            declined: store.declined_revisions()?,
            settled: shared.settings.settled(),
            protection: crate::access::protection(records, store.integrity(), &shared.user.home),
        }))
    }

    pub fn view(&self) -> WithoutApproval<'_> {
        WithoutApproval {
            unapproved: Unapproved {
                starter: &self.starter,
                exported: &self.exported,
                keyed: &self.keyed,
                declined: &self.declined,
                settled: self.settled,
            },
            protection: &self.protection,
        }
    }
}

/// Stores each shipped preset the entry's command names that no profile of its name holds, when
/// the command runs without approval, and for a flow each one its children name that do, at any
/// depth (`spec/environment/profiles.md`, presets): the runtime's own `profile_definition`
/// records with no decision, before the run that needs them is prepared. Nothing is stored for a
/// command that needs approval, whose first grant stores them, nor in lockdown.
pub(crate) fn store_presets(
    shared: &Shared,
    store: &mut Store,
    catalogue: &Catalogue,
    entry: &Entry,
    now: i64,
) -> Result<(), StoreError> {
    if store.integrity().lockdown().is_some() {
        return Ok(());
    }
    let mut waiting = vec![entry];
    let mut seen = BTreeSet::new();
    let mut named: Vec<(&Entry, &str)> = Vec::new();
    while let Some(entry) = waiting.pop() {
        if !entry.id.as_deref().is_some_and(|id| seen.insert(id)) {
            continue;
        }
        let profiles = match (&entry.command, entry.version_2.as_deref()) {
            (_, Some(command)) => command.frontmatter.profiles.as_ref(),
            (Some(command), None) => command.frontmatter.profiles.as_ref(),
            (None, None) => None,
        };
        named.extend(
            profiles
                .into_iter()
                .flatten()
                .map(|name| (entry, name.as_str())),
        );
        if let Some(flow) = entry.version_2.as_deref() {
            for child in overcoil_catalogue::compose::named_children(flow) {
                waiting.extend(
                    catalogue
                        .by_id(&child)
                        .into_iter()
                        .filter(|entry| entry.is_present()),
                );
            }
        }
    }
    if named.is_empty() {
        return Ok(());
    }
    let rows = store.profiles()?;
    named.retain(|(_, name)| !rows.iter().any(|row| row.name == *name));
    if named.is_empty() {
        return Ok(());
    }
    let records = store.records()?;
    let chain = ChainView::new(&records);
    let Some(read) = Read::of(shared, store, &records)? else {
        return Ok(());
    };
    let view = read.view();
    let mut payloads = Vec::new();
    let mut writes = Vec::new();
    let mut stored = BTreeSet::new();
    for (entry, name) in named {
        if stored.contains(name) || !runs_without_approval(entry, &chain, &view) {
            continue;
        }
        // A name that resolves to nothing is refused at the run's own gate.
        if let Ok(Some(resolved)) = crate::profiles::resolve(name, &rows, &chain)
            && let Some((payload, write)) = resolved.first_grant()
        {
            stored.insert(name);
            payloads.push(payload);
            writes.push(write);
        }
    }
    if !payloads.is_empty() {
        store.append_answering(payloads, &writes, None, None, now)?;
    }
    Ok(())
}

/// Whether the run's requester is a button's principal, of kind `raycast` or `stream_deck`, while
/// a button needs approval (condition 4).
pub(crate) fn button_requester(chain: &ChainView<'_>, principal_id: &str, needs: &Needs) -> bool {
    needs.button
        && chain.enrollment(principal_id).is_some_and(|enrollment| {
            crate::gates::button_of(enrollment.payload.client_kind).is_some()
        })
}

/// Condition 8, the requester's: a run an agent's principal, of kind `mcp`, requests runs
/// without approval only while the person's grant of `runs.without_approval` to it is in force
/// (`spec/policy/approval.md`, commands that need no approval). The app, the command-line tool
/// and every other kind need none.
pub(crate) fn requester_allowed(chain: &ChainView<'_>, principal_id: &str) -> bool {
    chain
        .enrollment(principal_id)
        .is_none_or(|enrollment| match enrollment.payload.client_kind {
            ClientKind::Mcp => chain
                .grant_in_force(principal_id, Capability::RunsWithoutApproval)
                .is_some(),
            _ => true,
        })
}

/// The admission gate's refusal of a run that meets every other condition for running without
/// approval but whose requester fails condition 8: `not_approved` with the reason
/// `client_not_allowed`. Reviewing the command lifts nothing here, so its next step is the app's
/// Connections window, where the person allows the agent, in place of the code's usual one.
pub(crate) fn client_not_allowed(command: &str) -> Box<ProtocolError> {
    let mut refusal = error::error(
        "not_approved",
        format!(
            "{command} needs approval to run from this agent: the person hasn\u{2019}t allowed it to run commands without approval. They can allow it for this agent in Overcoil\u{2019}s Connections window, or run the command themselves."
        ),
        None,
        json!({"reason": "client_not_allowed"}),
    );
    refusal.next_step = Some(NextStep {
        text: CLIENT_NOT_ALLOWED_NEXT_STEP.to_owned(),
        ..error::action_step("open_app")
    });
    refusal
}

/// What the person does about a `client_not_allowed` refusal.
pub(crate) const CLIENT_NOT_ALLOWED_NEXT_STEP: &str =
    "Allow this agent to run commands without approval in Overcoil\u{2019}s Connections window.";

/// The members of a command's file conditions 1 to 4 and 7 read (`spec/policy/approval.md`,
/// commands that need no approval).
struct Members<'a> {
    id: &'a str,
    env: Option<&'a BTreeMap<String, EnvValue>>,
    profiles: Option<&'a [String]>,
    scheduled: bool,
    buttons: bool,
    risk: Risk,
}

impl<'a> Members<'a> {
    fn of(command: &'a Command) -> Self {
        let frontmatter = &command.frontmatter;
        Self {
            id: &frontmatter.id,
            env: frontmatter.env.as_ref(),
            profiles: frontmatter.profiles.as_deref(),
            scheduled: frontmatter.schedule.is_some(),
            buttons: frontmatter.buttons.is_some(),
            risk: frontmatter.risk,
        }
    }

    fn of_v2(frontmatter: &'a v2::Frontmatter) -> Self {
        Self {
            id: &frontmatter.id,
            env: frontmatter.env.as_ref(),
            profiles: frontmatter.profiles.as_deref(),
            scheduled: frontmatter.schedule.is_some(),
            buttons: frontmatter.buttons.is_some(),
            risk: frontmatter.risk,
        }
    }

    /// Whether the version needs approval, whoever requests a run of it. The risk comes first:
    /// `high`, which the canonical word `destructive` stands for, always does. A `low` one, which
    /// the earlier word `confirm` is, does only where a stricter value in force says so.
    fn need_approval(&self, unapproved: &Unapproved<'_>, needs: &Needs) -> bool {
        let risky = match self.risk {
            Risk::Destructive => true,
            Risk::Confirm => needs.risk_confirm,
            Risk::Low => false,
        };
        let secret = || {
            self.env
                .into_iter()
                .flatten()
                .any(|(_, value)| matches!(value, EnvValue::Secret(_)))
        };
        let profile = || self.profiles.is_some_and(|profiles| !profiles.is_empty());
        let on_button = || {
            self.buttons
                || unapproved.exported.contains(self.id)
                || unapproved.keyed.contains(self.id)
        };
        risky
            || needs.always
            || ((needs.secret || needs.access) && secret())
            || (needs.access && profile())
            || (needs.schedule && self.scheduled)
            || (needs.button && on_button())
    }
}

/// Whether a command's version needs approval as its file, the records and the settings in force
/// say, whoever requests it: conditions 1 to 4 and 7.
pub(crate) fn command_needs_approval(
    command: &Command,
    unapproved: &Unapproved<'_>,
    needs: &Needs,
) -> bool {
    Members::of(command).need_approval(unapproved, needs)
}

/// [`command_needs_approval`] for a version 2 file, a flow's included. A flow's condition 7 reads
/// its own `risk`, never a child's (`spec/policy/flows.md`, a flow without approval).
pub(crate) fn frontmatter_needs_approval(
    frontmatter: &v2::Frontmatter,
    unapproved: &Unapproved<'_>,
    needs: &Needs,
) -> bool {
    Members::of_v2(frontmatter).need_approval(unapproved, needs)
}

/// Whether the person declined one of `revisions` of `command_id`, its full-file and its content
/// revision, while a decline blocks runs without approval.
pub(crate) fn declined(
    unapproved: &Unapproved<'_>,
    command_id: &str,
    revisions: &[&str],
    needs: &Needs,
) -> bool {
    needs.decline_blocks
        && revisions.iter().any(|revision| {
            unapproved
                .declined
                .contains(&(command_id.to_owned(), (*revision).to_owned()))
        })
}

/// The admission gate's refusal of a version the person declined.
pub(crate) fn rejected(name: &str) -> Box<ProtocolError> {
    error::error(
        "not_approved",
        format!("The person declined this version of {name}."),
        None,
        json!({"reason": "rejected"}),
    )
}

/// Whether the person withdrew the approval of this very version: the command's current
/// generation is revoked and names this executable digest. A withdrawn version never runs without
/// approval; a changed one is another version (`spec/policy/eligibility.md`, the rule).
pub(crate) fn withdrawn(
    chain: &ChainView<'_>,
    command_id: &str,
    executable_digest: Option<&str>,
) -> bool {
    chain.admission(command_id).is_some_and(|current| {
        chain.admission_revoked(command_id, current.payload.generation)
            && executable_digest == Some(current.payload.executable_digest.as_str())
    })
}

/// Whether a catalogue entry's command needs approval, as `command.list` and `command.show`
/// report it in `needs_approval` (`spec/protocol/operations.md`, approval and provenance): none
/// for a file that isn't present and valid, so a broken file is never said to need nothing;
/// otherwise false exactly when its current file meets conditions 1 to 5 and 7 as the gates read
/// them for a requester that is no button's, meets condition 6 as far as the file fixes it among
/// the protected locations in force ([`fixed_by_file`]), the version isn't one the person
/// declined, and this runtime can start such a run at all. A flow needs none whatever its
/// children do, since each step is decided for its child. The gate still decides each run. Every
/// condition reads the approval keys in force on `chain` for the command in its folder, for no
/// client ([`Needs`]).
pub fn needs_approval(
    entry: &Entry,
    chain: &ChainView<'_>,
    unapproved: Option<(&Unapproved<'_>, &Protection)>,
) -> Option<bool> {
    if !entry.is_present() || entry.state != CatalogueState::Valid {
        return None;
    }
    let id = entry.id.as_deref()?;
    let view;
    let command = match (&entry.command, &entry.version_2) {
        (Some(command), _) => Some(command),
        (None, Some(command)) if command.kind != Kind::Flow => {
            view = command.version_1()?;
            Some(&view)
        }
        (None, Some(_)) => None,
        (None, None) => return None,
    };
    let Some((unapproved, protection)) = unapproved else {
        return Some(true);
    };
    let needs = Needs::of_entry(chain, entry, None, unapproved);
    let content = overcoil_format::content_revision(&entry.bytes);
    let mut revisions = vec![content.as_str()];
    revisions.extend(entry.full_file_revision.as_deref());
    let version_2 = entry.version_2.as_deref();
    let by_file = match (command, version_2) {
        (Some(command), _) => {
            let params = version_2.and_then(|command| command.frontmatter.params.as_deref());
            command_needs_approval(command, unapproved, &needs)
                || fixed_by_file(command, params, protection, unapproved.starter)
                    .need_approval(&needs, unapproved.starter)
        }
        (None, Some(flow)) => frontmatter_needs_approval(&flow.frontmatter, unapproved, &needs),
        (None, None) => return None,
    };
    Some(by_file || declined(unapproved, id, &revisions, &needs))
}

/// What a file fixes that starts its runs under Overcoil's responsibility.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fixed {
    /// A path the file fixes lies in this protected location.
    Location { location: Location, by: NamedBy },
    /// The executable the file names by an absolute path lies in a bundle Overcoil's team signed.
    Bundle,
    /// The executable the file names by an absolute path lies in another command's bundle, which
    /// only that command's runs start from as themselves.
    OtherCommand(PathBuf),
}

/// What a command's file alone settles of condition 6 and of how its runs start
/// (`spec/policy/approval.md`, what the file fixes).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileFixes {
    /// Everything it fixes that starts its runs under Overcoil's responsibility, in order.
    pub overcoil: Vec<Fixed>,
    /// It runs the bundled Bash, as a `bash` block or an `argv` program that names it.
    pub bundled_bash: bool,
    /// It names an executable, by an absolute path, inside a command's bundle macOS may refuse to
    /// start or one waiting to be removed: such a run is refused however it would start.
    pub refused_program: bool,
    /// The protected-location registry didn't parse, or the folders added to it can't be known,
    /// so no path the file fixes can be placed.
    pub unplaced: bool,
}

impl FileFixes {
    /// How a run without approval of the file starts, as far as the file says: under Overcoil's
    /// responsibility when it fixes anything that calls for it, and as its own process otherwise.
    pub fn responsibility(&self) -> Responsibility {
        if self.overcoil.is_empty() {
            Responsibility::Disclaimed
        } else {
            Responsibility::Overcoil
        }
    }

    /// Whether the file fixes a path in `location`.
    pub fn holds(&self, location: &Location) -> bool {
        self.overcoil.iter().any(
            |fixed| matches!(fixed, Fixed::Location { location: held, .. } if held == location),
        )
    }

    /// Whether what the file fixes makes it need approval: anything that starts its runs under
    /// Overcoil's responsibility while the one choice asks for that, a program or path no run
    /// could start from or be placed, and the bundled Bash where a run would start its command's
    /// bundle and this runtime can sign none.
    pub fn need_approval(&self, needs: &Needs, starter: &Starter) -> bool {
        self.unplaced
            || self.refused_program
            || (needs.access && !self.overcoil.is_empty())
            || (self.overcoil.is_empty() && self.bundled_bash && starter.bundles_refused())
    }
}

/// What `command`'s file fixes, its version 2 declarations `version_2` included when it has them,
/// among the locations `protection` holds in force for the login user: in order, the working
/// directory its `cwd` names, an `argv` executable written as an absolute path, then each `path`
/// parameter's default, resolved against that working directory, and each version 2 `path`
/// parameter whose every `within` root lies in a protected location, since every value it binds
/// does. Each path is placed as `spec/environment/baseline.md` places one, so nothing inside a
/// protected location is read. A path bound at run time, the rest of the `PATH` search and a `#!`
/// line are the gate's to read.
pub fn fixed_by_file(
    command: &Command,
    version_2: Option<&[v2::Parameter]>,
    protection: &Protection,
    starter: &Starter,
) -> FileFixes {
    let home = protection.home();
    let mut fixes = FileFixes {
        bundled_bash: command.run.runner == Runner::Bash,
        ..FileFixes::default()
    };
    // The path with its links resolved, when it lies outside every protected location.
    let at = |fixes: &mut FileFixes, by: NamedBy, path: &Path| match locations::place(
        path, protection,
    ) {
        Err(_) => {
            fixes.unplaced = true;
            None
        }
        Ok(Placed {
            location: Some(location),
            ..
        }) => {
            fixes.overcoil.push(Fixed::Location { location, by });
            None
        }
        Ok(placed) => Some(placed.path),
    };
    let Some(cwd) = workspace_path(&command.frontmatter.cwd, home) else {
        // A workspace this Mac hasn't configured leaves every run unprepared.
        return fixes;
    };
    at(&mut fixes, NamedBy::WorkingDirectory, &cwd);
    if command.run.runner == Runner::Argv
        && let Some(ArgvElement::Literal(program)) = command.run.argv.first()
    {
        // The bundled directory always comes first on PATH, even with profiles. A literal `bash`
        // names the bundled executable whenever that first candidate is usable.
        let named = if program.starts_with('/') {
            Some(PathBuf::from(program))
        } else {
            starter
                .bundled
                .clone()
                .filter(|_| program == overcoil_engine::bash::EXECUTABLE_NAME)
                .filter(|bundled| overcoil_engine::bash::executable(bundled.parent()).is_ok())
        };
        if let Some(placed) =
            named.and_then(|program| at(&mut fixes, NamedBy::Executable, &program))
        {
            if starter.is_bundled_bash(&placed) {
                fixes.bundled_bash = true;
            } else if starter.in_unstartable_bundle(&placed) || starter.in_apart_bundle(&placed) {
                fixes.refused_program = true;
            } else if starter.in_other_bundle(&command.frontmatter.id, &placed) {
                fixes.overcoil.push(Fixed::OtherCommand(placed));
            } else if starter.in_own_bundle(&placed) {
                fixes.overcoil.push(Fixed::Bundle);
            }
        }
    }
    for param in command.frontmatter.params.iter().flatten() {
        if let Parameter::Path {
            name,
            default: Some(default),
            ..
        } = param
        {
            at(
                &mut fixes,
                NamedBy::Input(name.clone()),
                &paths::resolve_input(&cwd, default),
            );
        }
    }
    for param in version_2.into_iter().flatten() {
        let v2::Parameter::Path {
            name,
            within: Some(roots),
            ..
        } = param
        else {
            continue;
        };
        // Every value lies in a protected location only when every root does.
        let mut held = Vec::new();
        for root in roots {
            match workspace_path(root, home).map(|root| locations::place(&root, protection)) {
                Some(Ok(Placed {
                    location: Some(location),
                    ..
                })) => held.push(location),
                Some(Err(_)) => fixes.unplaced = true,
                _ => {
                    held.clear();
                    break;
                }
            }
        }
        fixes
            .overcoil
            .extend(held.into_iter().map(|location| Fixed::Location {
                location,
                by: NamedBy::Input(name.clone()),
            }));
    }
    fixes
}

/// Where the program a run starts lies, the interpreter its `#!` line names included, once its
/// links are resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {
    /// The bundled Bash itself.
    BundledBash,
    /// Outside every bundle of Overcoil's and of another command, so macOS judges a disclaimed
    /// run of it as itself.
    Outside,
    /// In a bundle signed by Overcoil's team: such a run starts under Overcoil's responsibility.
    Overcoil,
    /// In another command's bundle: such a run starts under Overcoil's responsibility too, never
    /// as that command.
    OtherCommand,
    /// In a command's bundle macOS may refuse to start.
    Refused,
    /// In a bundle waiting to be removed or being signed, which nothing starts from.
    Apart,
    /// In this protected location.
    Protected(Location),
    /// It can't be placed or read.
    Unreadable,
}

/// The folder a `cwd`, or a `within` root written as one, names for the login user whose home
/// folder is `home`, as written and before any link is resolved; none for a workspace this Mac
/// hasn't configured.
pub(crate) fn workspace_path(cwd: &Cwd, home: &Path) -> Option<PathBuf> {
    match cwd {
        Cwd::Absolute(path) => Some(PathBuf::from(path)),
        Cwd::Workspace { workspace, path } if workspace == "home" => Some(home.join(path)),
        Cwd::Workspace { .. } => None,
    }
}

/// The interpreter a script's `#!` line names, read from its first bytes, or none for a file that
/// doesn't start with one. An interpreter named relatively is taken against `cwd`, as the kernel
/// looks it up.
pub(crate) fn interpreter(executable: &Path, cwd: &Path) -> io::Result<Option<PathBuf>> {
    use std::io::Read;
    let mut head = [0u8; 512];
    let mut file = fs::File::open(executable)?;
    let mut read = 0;
    while read < head.len() {
        match file.read(&mut head[read..])? {
            0 => break,
            count => read += count,
        }
    }
    let head = &head[..read];
    let Some(line) = head.strip_prefix(b"#!") else {
        return Ok(None);
    };
    let line = line.split(|byte| *byte == b'\n').next().unwrap_or_default();
    let named: Vec<u8> = line
        .iter()
        .copied()
        .skip_while(|byte| *byte == b' ' || *byte == b'\t')
        .take_while(|byte| !matches!(byte, b' ' | b'\t' | b'\r'))
        .collect();
    if named.is_empty() {
        return Ok(None);
    }
    let named = PathBuf::from(std::ffi::OsString::from(
        String::from_utf8_lossy(&named).into_owned(),
    ));
    Ok(Some(if named.is_absolute() {
        named
    } else {
        cwd.join(named)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Hashes a file's bytes, and calls a bundle Overcoil's when its name says so or it is a
    /// command's; counts the bundles it signs and records the ones it forgets.
    #[derive(Default)]
    struct Hashing {
        hashes: AtomicUsize,
        signed: AtomicUsize,
        signing_fails: std::sync::atomic::AtomicBool,
        seal_breaks: std::sync::atomic::AtomicBool,
        forget_fails: std::sync::atomic::AtomicBool,
        forgotten: Mutex<Vec<(PathBuf, String)>>,
    }

    impl Platform for Hashing {
        fn spawner(&self) -> Arc<dyn DisclaimedSpawn> {
            unreachable!("no test here spawns")
        }

        fn code_directory_hash(&self, path: &Path) -> Option<Vec<u8>> {
            self.hashes.fetch_add(1, Ordering::SeqCst);
            fs::read(path)
                .ok()
                .map(|bytes| crate::digests::sha256_hex(&bytes).into_bytes())
        }

        fn signed_by_own_team(&self, bundle: &Path) -> bool {
            // As a runtime that can't tell its own team answers for every bundle.
            bundle
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("Overcoil"))
                || fs::read_to_string(bundle.join("Contents/Info.plist"))
                    .is_ok_and(|plist| plist.contains(IDENTIFIER_PREFIX))
        }

        fn verified_signature(&self, path: &Path) -> Option<Signature> {
            let (identifier, code_directory_hash) = overcoil_fixtures::signing::verified(path)?;
            Some(Signature {
                identifier,
                team: None,
                code_directory_hash,
            })
        }

        fn sign_bundle(&self, bundle: &Path, identifier: &str) -> Result<(), String> {
            self.signed.fetch_add(1, Ordering::SeqCst);
            if self.signing_fails.load(Ordering::SeqCst) {
                return Err("codesign failed".to_owned());
            }
            overcoil_fixtures::signing::sign(bundle, identifier)
                .map_err(|error| error.to_string())?;
            if self.seal_breaks.load(Ordering::SeqCst) {
                fs::write(bundle.join("Contents/Info.plist"), b"changed").unwrap();
            }
            Ok(())
        }

        fn forget(&self, bundle: &Path, identifier: &str) -> Result<(), String> {
            if self.forget_fails.load(Ordering::SeqCst) {
                return Err("tccutil failed".to_owned());
            }
            self.forgotten
                .lock()
                .unwrap()
                .push((bundle.to_path_buf(), identifier.to_owned()));
            Ok(())
        }

        fn preflight(
            &self,
            _program: &Path,
            _env: &BTreeMap<String, String>,
        ) -> Result<crate::privacy::Answers, String> {
            unreachable!("no test here probes")
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "overcoil-unapproved-unit-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn starter(dir: &Path) -> Starter {
        starter_and_platform(dir).0
    }

    fn starter_and_platform(dir: &Path) -> (Starter, Arc<Hashing>) {
        let bash_dir = dir.join("Overcoil.app/Contents/Resources/bash");
        fs::create_dir_all(&bash_dir).unwrap();
        fs::write(bash_dir.join("bash"), b"the bundled bash").unwrap();
        let platform = Arc::new(Hashing::default());
        let starter = Starter::new(
            Arc::clone(&platform) as Arc<dyn Platform>,
            &dir.join("support"),
            Some(&bash_dir),
        );
        (starter, platform)
    }

    const FIRST: &str = "0b1c2d3e-4f50-4612-8734-956a7b8c9d0e";
    const SECOND: &str = "1f2e3d4c-5b6a-4798-8a9b-0c1d2e3f4a5b";

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn each_command_runs_from_a_bundle_of_its_own_named_after_it() {
        let dir = scratch("bundle-identity");
        let starter = starter(&dir);
        let first = starter.command_bash(FIRST, "tidy-downloads").unwrap();
        let bundle = dir.join(format!("support/bash/commands/{FIRST}.app"));
        assert_eq!(first, bundle.join("Contents/MacOS/bash"));
        assert_eq!(fs::read(&first).unwrap(), b"the bundled bash");
        assert_eq!(mode(&first), 0o755);
        assert_eq!(mode(&dir.join("support/bash/commands")), 0o700);
        let plist = fs::read_to_string(bundle.join("Contents/Info.plist")).unwrap();
        assert_eq!(plist, info_plist(FIRST, "tidy-downloads"));
        for member in [
            format!("<key>CFBundleIdentifier</key>\n\t<string>dev.overcoil.run.{FIRST}</string>"),
            "<key>CFBundleName</key>\n\t<string>tidy-downloads</string>".to_owned(),
            "<key>CFBundleDisplayName</key>\n\t<string>tidy-downloads</string>".to_owned(),
            "<key>CFBundleExecutable</key>\n\t<string>bash</string>".to_owned(),
            "<key>LSBackgroundOnly</key>\n\t<true/>".to_owned(),
        ] {
            assert!(plist.contains(&member), "{member}");
        }
        assert_eq!(
            plist_name(plist.as_bytes(), FIRST).as_deref(),
            Some("tidy-downloads")
        );
        assert_eq!(plist_name(plist.as_bytes(), SECOND), None);
        assert_eq!(
            bundle_identifier(FIRST),
            format!("dev.overcoil.run.{FIRST}")
        );

        let second = starter.command_bash(SECOND, "print-message").unwrap();
        assert_ne!(first, second, "two commands start from two bundles");
        assert!(second.starts_with(dir.join(format!("support/bash/commands/{SECOND}.app"))));
        // Nothing but a command id names a bundle.
        for id in [
            "../escape",
            "",
            "0B1C2D3E-4F50-4612-8734-956A7B8C9D0E",
            "x.app",
        ] {
            assert_eq!(starter.command_bash(id, "name"), None, "{id}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The bundles a platform signed so far, the one that shows it can sign any left out.
    fn signed(platform: &Hashing) -> usize {
        platform.signed.load(Ordering::SeqCst).saturating_sub(1)
    }

    /// The names in `dir`, none when it doesn't exist.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn inode(path: &Path) -> u64 {
        std::os::unix::fs::MetadataExt::ino(&fs::metadata(path).unwrap())
    }

    #[test]
    fn a_bundle_is_kept_across_revisions_and_made_again_when_it_differs() {
        let dir = scratch("bundle-reuse");
        let (starter, platform) = starter_and_platform(&dir);
        let run = |name: &str| starter.command_bash(FIRST, name).unwrap();
        let bundle = dir.join(format!("support/bash/commands/{FIRST}.app"));
        let plist = bundle.join("Contents/Info.plist");
        let program = run("tidy-downloads");
        assert_eq!(signed(&platform), 1);
        // A later revision runs from the same bundle, signed once.
        let kept = inode(&program);
        assert_eq!(run("tidy-downloads"), program);
        assert_eq!((signed(&platform), inode(&program)), (1, kept));
        // A renamed command keeps its identifier; its bundle's name follows the file, so it is
        // signed again.
        run("tidy-everything");
        assert_eq!(
            fs::read_to_string(&plist).unwrap(),
            info_plist(FIRST, "tidy-everything")
        );
        assert_eq!(signed(&platform), 2);

        // Whatever changed in the bundle, the whole of it is made again.
        let bundled = dir.join("Overcoil.app/Contents/Resources/bash/bash");
        let changes: [(&str, &dyn Fn()); 6] = [
            ("the program", &|| {
                fs::write(&program, b"something else").unwrap()
            }),
            ("a link for the program", &|| {
                fs::remove_file(&program).unwrap();
                std::os::unix::fs::symlink(&bundled, &program).unwrap();
            }),
            ("the Info.plist", &|| {
                fs::write(&plist, info_plist(SECOND, "tidy-everything")).unwrap();
            }),
            // Signed soundly again by another process of the person's, as anyone can ad hoc.
            ("a program signed again", &|| {
                fs::write(&program, b"something else").unwrap();
                overcoil_fixtures::signing::sign(&bundle, &bundle_identifier(FIRST)).unwrap();
            }),
            ("another identifier", &|| {
                overcoil_fixtures::signing::sign(&bundle, &bundle_identifier(SECOND)).unwrap();
            }),
            ("no signature", &|| {
                fs::remove_dir_all(bundle.join("Contents/_CodeSignature")).unwrap();
            }),
        ];
        for (times, (how, change)) in changes.iter().enumerate() {
            change();
            assert_eq!(run("tidy-everything"), program, "{how}");
            assert_eq!(signed(&platform), 3 + times, "{how}");
            assert_eq!(fs::read(&program).unwrap(), b"the bundled bash", "{how}");
            assert!(fs::symlink_metadata(&program).unwrap().is_file(), "{how}");
            assert_eq!(
                fs::read_to_string(&plist).unwrap(),
                info_plist(FIRST, "tidy-everything"),
                "{how}"
            );
        }

        // A bundle folder that is a link is replaced by a folder of its own.
        let second_bundle = dir.join(format!("support/bash/commands/{SECOND}.app"));
        let elsewhere = dir.join("elsewhere.app");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &second_bundle).unwrap();
        let second = starter.command_bash(SECOND, "print-message").unwrap();
        assert!(fs::symlink_metadata(&second_bundle).unwrap().is_dir());
        assert!(second.starts_with(&second_bundle));
        assert_eq!(names(&elsewhere), [] as [&str; 0]);
        // Nothing a signing made is left beside the bundles.
        assert_eq!(
            names(&dir.join("support/bash/commands")),
            [format!("{FIRST}.app"), format!("{SECOND}.app")]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The hash a bundle must have isn't stored: a new runtime signs one of its own to learn it,
    /// and keeps the bundle that has it, so macOS keeps the grants it holds.
    #[test]
    fn a_new_runtime_keeps_a_bundle_it_would_sign_the_same_and_replaces_any_other() {
        let dir = scratch("bundle-restart");
        let program = starter(&dir).command_bash(FIRST, "tidy-downloads").unwrap();
        let kept = inode(&program);
        let (again, platform) = starter_and_platform(&dir);
        assert_eq!(
            again.command_bash(FIRST, "tidy-downloads"),
            Some(program.clone())
        );
        assert_eq!((signed(&platform), inode(&program)), (1, kept));
        // One an earlier release left around the bundled Bash's own signature, or one signed
        // around another program, is replaced before anything starts from it.
        let bundle = dir.join(format!("support/bash/commands/{FIRST}.app"));
        for resigned in [false, true] {
            fs::write(&program, b"an earlier release's bash").unwrap();
            if resigned {
                overcoil_fixtures::signing::sign(&bundle, &bundle_identifier(FIRST)).unwrap();
            } else {
                fs::remove_dir_all(bundle.join("Contents/_CodeSignature")).unwrap();
            }
            starter(&dir).command_bash(FIRST, "tidy-downloads").unwrap();
            assert_eq!(fs::read(&program).unwrap(), b"the bundled bash");
        }
        // A signing the last runtime never finished is no obstacle.
        fs::create_dir_all(dir.join("support/bash/commands/.signing/left.app/Contents")).unwrap();
        assert!(
            starter(&dir)
                .command_bash(SECOND, "print-message")
                .is_some()
        );
        assert!(!dir.join("support/bash/commands/.signing").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_bundle_is_made_again_when_the_bundled_bash_changes() {
        let dir = scratch("bundle-source");
        let (starter, platform) = starter_and_platform(&dir);
        let program = starter.command_bash(FIRST, "tidy-downloads").unwrap();
        fs::write(
            dir.join("Overcoil.app/Contents/Resources/bash/bash"),
            b"an updated bundled bash",
        )
        .unwrap();
        assert_eq!(
            starter.command_bash(FIRST, "tidy-downloads"),
            Some(program.clone())
        );
        assert_eq!(fs::read(&program).unwrap(), b"an updated bundled bash");
        assert_eq!(
            fs::read(dir.join("support/bash/bash")).unwrap(),
            b"an updated bundled bash",
            "the copy it is made from is written first"
        );
        assert_eq!(signed(&platform), 2);
        // A bundle that can't be written leaves the run needing approval, and other commands'
        // bundles startable.
        let commands = dir.join("support/bash/commands");
        fs::write(&program, b"something else").unwrap();
        fs::set_permissions(&commands, fs::Permissions::from_mode(0o500)).unwrap();
        assert_eq!(starter.command_bash(FIRST, "tidy-downloads"), None);
        assert!(!starter.bundles_refused());
        fs::set_permissions(&commands, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(starter.command_bash(FIRST, "tidy-downloads"), Some(program));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn archiving_removes_the_bundle_and_its_records_and_a_failed_removal_holds_its_runs() {
        let dir = scratch("bundle-removal");
        let (starter, platform) = starter_and_platform(&dir);
        let commands = dir.join("support/bash/commands");
        starter.command_bash(FIRST, "tidy-downloads").unwrap();
        starter.command_bash(SECOND, "print-message").unwrap();
        starter.remove_bundle(FIRST).unwrap();
        assert!(!commands.join(format!("{FIRST}.app")).exists());
        assert!(!commands.join(format!(".removing/{FIRST}.app")).exists());
        assert_eq!(
            *platform.forgotten.lock().unwrap(),
            [(
                commands.join(format!(".removing/{FIRST}.app")),
                format!("dev.overcoil.run.{FIRST}")
            )]
        );
        assert!(
            commands.join(format!("{SECOND}.app")).exists(),
            "only its own"
        );
        // A command with no bundle has nothing to remove.
        starter.remove_bundle(FIRST).unwrap();
        assert_eq!(platform.forgotten.lock().unwrap().len(), 1);

        // While its records can't be removed, the bundle waits and the command runs nothing
        // without approval, since a new bundle would carry the same identifier and its grants.
        platform.forget_fails.store(true, Ordering::SeqCst);
        assert!(starter.remove_bundle(SECOND).is_err());
        assert!(!commands.join(format!("{SECOND}.app")).exists());
        let pending = commands.join(format!(".removing/{SECOND}.app"));
        assert!(pending.is_dir());
        assert_eq!(starter.command_bash(SECOND, "print-message"), None);
        assert!(!commands.join(format!("{SECOND}.app")).exists());
        // Once they can be, the command's next run removes it first and starts afresh.
        platform.forget_fails.store(false, Ordering::SeqCst);
        let program = starter.command_bash(SECOND, "print-message").unwrap();
        assert!(!pending.exists());
        assert!(program.starts_with(commands.join(format!("{SECOND}.app"))));
        assert_eq!(
            platform.forgotten.lock().unwrap().last().unwrap(),
            &(pending, format!("dev.overcoil.run.{SECOND}"))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_waiting_bundle_is_named_by_its_identifier_before_its_records_are_removed() {
        let dir = scratch("bundle-renamed");
        let (starter, platform) = starter_and_platform(&dir);
        let program = starter.command_bash(FIRST, "tidy-downloads").unwrap();
        let plist = program
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("Info.plist");
        fs::write(&plist, b"<plist>something else</plist>").unwrap();
        starter.remove_bundle(FIRST).unwrap();
        assert_eq!(platform.forgotten.lock().unwrap().len(), 1);
        assert!(
            !dir.join(format!("support/bash/commands/.removing/{FIRST}.app"))
                .exists()
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Whether a disclaimed run of `program` would be judged as itself or its command, outside
    /// every bundle of Overcoil's.
    fn outside_overcoils(starter: &Starter, program: &Path, protection: &Protection) -> bool {
        !matches!(
            starter.program(FIRST, program, protection, Path::new("/"), false),
            Program::Overcoil | Program::BundledBash | Program::Protected(_) | Program::Unreadable
        )
    }

    #[test]
    fn a_commands_bundle_isnt_one_of_overcoils_own_while_its_info_plist_is_the_runtimes() {
        let dir = scratch("bundle-own");
        let starter = starter(&dir);
        let program = starter.command_bash(FIRST, "tidy-downloads").unwrap();
        let home = dir.join("home");
        assert!(!starter.in_own_bundle(&program));
        assert!(outside_overcoils(
            &starter,
            &program,
            &Protection::builtin(&home)
        ));
        let script = dir.join("script");
        fs::write(&script, format!("#!{}\n", program.display())).unwrap();
        assert!(outside_overcoils(
            &starter,
            &script,
            &Protection::builtin(&home)
        ));
        // One whose Info.plist names anything else is judged by its signature, which this
        // platform can't tell from Overcoil's.
        let plist = program
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("Info.plist");
        fs::write(
            &plist,
            info_plist(FIRST, "tidy-downloads").replace(".run.", ".run.x"),
        )
        .unwrap();
        assert!(starter.in_own_bundle(&program));
        // Its signature no longer covers it, so no run starts it whatever it is judged as.
        let protection = Protection::builtin(&home);
        assert_eq!(
            starter.program(FIRST, &program, &protection, Path::new("/"), false),
            Program::Refused
        );
        // And so does one outside the folder of command bundles.
        let moved = dir.join(format!("{FIRST}.app"));
        fs::write(&plist, info_plist(FIRST, "tidy-downloads")).unwrap();
        fs::rename(
            program
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap(),
            &moved,
        )
        .unwrap();
        assert!(starter.in_own_bundle(&moved.join("Contents/MacOS/bash")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_program_in_another_commands_bundle_is_that_commands_and_never_this_ones() {
        let dir = scratch("bundle-other");
        let starter = starter(&dir);
        let home = dir.join("home");
        let cwd = Path::new("/");
        let first = starter.command_bash(FIRST, "tidy-downloads").unwrap();
        let second = starter.command_bash(SECOND, "print-message").unwrap();
        let protection = Protection::builtin(&home);
        let judged =
            |id: &str, program: &Path| starter.program(id, program, &protection, cwd, false);
        // Its own bundle's program is its own; the other command's isn't, nor is a link to it,
        // nor a script whose `#!` line names it.
        assert_eq!(judged(FIRST, &first), Program::Outside);
        assert_eq!(judged(FIRST, &second), Program::OtherCommand);
        assert_eq!(judged(SECOND, &first), Program::OtherCommand);
        let link = dir.join("linked");
        std::os::unix::fs::symlink(&second, &link).unwrap();
        assert_eq!(judged(FIRST, &link), Program::OtherCommand);
        let script = dir.join("script");
        fs::write(&script, format!("#!{} -e\n", second.display())).unwrap();
        assert_eq!(judged(FIRST, &script), Program::OtherCommand);
        let own_script = dir.join("own-script");
        fs::write(&own_script, format!("#!{}\n", first.display())).unwrap();
        assert_eq!(judged(FIRST, &own_script), Program::Outside);
        // Any other folder named like a bundle in the folder starts nothing, and neither does a
        // bundle waiting for its records to be removed, its own included.
        let stray = dir.join("support/bash/commands/Stray.app/Contents/MacOS/tool");
        fs::create_dir_all(stray.parent().unwrap()).unwrap();
        fs::write(&stray, b"#!/bin/sh\n").unwrap();
        assert_eq!(judged(FIRST, &stray), Program::Refused);
        assert!(starter.in_other_bundle(FIRST, &fs::canonicalize(&stray).unwrap()));
        let waiting = dir.join(format!(
            "support/bash/commands/.removing/{FIRST}.app/Contents/MacOS/bash"
        ));
        fs::create_dir_all(waiting.parent().unwrap()).unwrap();
        fs::write(&waiting, b"the bundled bash").unwrap();
        assert_eq!(judged(FIRST, &waiting), Program::Apart);
        // Outside the folder, nothing is another command's.
        let plain = dir.join("plain");
        fs::write(&plain, b"#!/bin/sh\n").unwrap();
        assert_eq!(judged(FIRST, &plain), Program::Outside);
        assert_eq!(judged(FIRST, &dir.join("missing")), Program::Unreadable);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_probe_asks_from_the_copy_and_each_bundle_made_the_runtimes_first() {
        let dir = scratch("bundle-programs");
        let starter = starter(&dir);
        let first = starter.command_bash(FIRST, "tidy-downloads").unwrap();
        let second = starter.command_bash(SECOND, "print-message").unwrap();
        fs::write(&first, b"something else").unwrap();
        let plist = second
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("Info.plist");
        fs::write(&plist, b"<plist/>").unwrap();
        fs::create_dir_all(dir.join("support/bash/commands/not-a-command.app")).unwrap();
        let copy = dir.join("support/bash/bash");
        let commands = dir.join("support/bash/commands");
        assert_eq!(
            starter.programs(),
            [
                crate::privacy::Program {
                    path: copy.clone(),
                    command_id: None,
                    start: Some(copy),
                },
                crate::privacy::Program {
                    path: commands.join(format!("{FIRST}.app")),
                    command_id: Some(FIRST.to_owned()),
                    start: Some(first.clone()),
                },
                crate::privacy::Program {
                    path: commands.join(format!("{SECOND}.app")),
                    command_id: Some(SECOND.to_owned()),
                    start: None,
                },
            ]
        );
        assert_eq!(fs::read(&first).unwrap(), b"the bundled bash");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A bundle that can't be signed, or whose signature doesn't hold, is never put in place and
    /// nothing starts from one already there; the probe asks only from the shared copy (decision
    /// 0065). A listing asks once, and the next run tries again.
    #[test]
    fn a_bundle_that_cant_be_signed_is_never_put_in_place_or_started() {
        for breaks in [false, true] {
            let dir = scratch(&format!("bundle-unsigned-{breaks}"));
            let commands = dir.join("support/bash/commands");
            let earlier = starter(&dir).command_bash(FIRST, "tidy-downloads").unwrap();
            fs::write(&earlier, b"an earlier release's bash").unwrap();
            let (starter, platform) = starter_and_platform(&dir);
            let fails = if breaks {
                &platform.seal_breaks
            } else {
                &platform.signing_fails
            };
            fails.store(true, Ordering::SeqCst);
            assert!(starter.bundles_refused());
            assert!(starter.bundles_refused());
            assert_eq!(platform.signed.load(Ordering::SeqCst), 1, "asked once");
            assert_eq!(starter.command_bash(FIRST, "tidy-downloads"), None);
            assert_eq!(starter.command_bash(SECOND, "print-message"), None);
            let copy = dir.join("support/bash/bash");
            assert_eq!(
                starter.programs(),
                [crate::privacy::Program {
                    path: copy.clone(),
                    command_id: None,
                    start: Some(copy),
                }]
            );
            assert_eq!(fs::read(&earlier).unwrap(), b"an earlier release's bash");
            assert_eq!(names(&commands), [format!("{FIRST}.app")]);

            fails.store(false, Ordering::SeqCst);
            assert!(starter.bundles_refused(), "a listing doesn't try again");
            assert!(starter.command_bash(FIRST, "tidy-downloads").is_some());
            assert!(!starter.bundles_refused());
            assert_eq!(fs::read(&earlier).unwrap(), b"the bundled bash");

            // One that fails later holds the bundled Bash's runs too, and keeps nothing it made.
            fails.store(true, Ordering::SeqCst);
            assert_eq!(starter.command_bash(SECOND, "print-message"), None);
            assert!(starter.bundles_refused());
            assert_eq!(names(&commands), [format!("{FIRST}.app")]);
            starter.retry_signing();
            assert!(starter.bundles_refused());
            fails.store(false, Ordering::SeqCst);
            starter.retry_signing();
            assert!(!starter.bundles_refused());
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// The runtime never signs bytes that aren't the bundled Bash's, which its signature would
    /// make sound, and signs nothing without a bundled Bash.
    #[test]
    fn only_the_bundled_bash_is_signed() {
        /// A platform that reads the bundled Bash's hash from any file, as a changed page leaves
        /// it, while the file's signature no longer holds.
        struct Changed(Hashing);
        impl Platform for Changed {
            fn spawner(&self) -> Arc<dyn DisclaimedSpawn> {
                self.0.spawner()
            }
            fn code_directory_hash(&self, _path: &Path) -> Option<Vec<u8>> {
                Some(b"the bundled bash's".to_vec())
            }
            fn signed_by_own_team(&self, bundle: &Path) -> bool {
                self.0.signed_by_own_team(bundle)
            }
            fn verified_signature(&self, _path: &Path) -> Option<Signature> {
                None
            }
            fn sign_bundle(&self, bundle: &Path, identifier: &str) -> Result<(), String> {
                self.0.sign_bundle(bundle, identifier)
            }
            fn forget(&self, bundle: &Path, identifier: &str) -> Result<(), String> {
                self.0.forget(bundle, identifier)
            }
            fn preflight(
                &self,
                program: &Path,
                env: &BTreeMap<String, String>,
            ) -> Result<crate::privacy::Answers, String> {
                self.0.preflight(program, env)
            }
        }
        let dir = scratch("only-bundled");
        drop(starter(&dir));
        let platform = Arc::new(Changed(Hashing::default()));
        let changed = Starter::new(
            Arc::clone(&platform) as Arc<dyn Platform>,
            &dir.join("support"),
            Some(&dir.join("Overcoil.app/Contents/Resources/bash")),
        );
        assert_eq!(changed.command_bash(FIRST, "tidy-downloads"), None);
        assert!(changed.bundles_refused());
        assert_eq!(platform.0.signed.load(Ordering::SeqCst), 0);

        let platform = Arc::new(Hashing::default());
        let without = Starter::new(
            Arc::clone(&platform) as Arc<dyn Platform>,
            &dir.join("other-support"),
            None,
        );
        assert!(!without.bundles_refused());
        assert_eq!(without.command_bash(FIRST, "tidy-downloads"), None);
        assert_eq!(platform.signed.load(Ordering::SeqCst), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A program or `#!` interpreter inside a command's bundle, the command's own and one waiting
    /// under `.removing` included, counts as one macOS may refuse to start unless the bundle's
    /// signature covers it, and always while none can be signed (decision 0065).
    #[test]
    fn a_program_inside_a_commands_bundle_is_refused_unless_its_signature_covers_it() {
        let dir = scratch("in-refused-bundle");
        let home = dir.join("home");
        let cwd = Path::new("/");
        let protection = Protection::builtin(&home);
        let (starter, platform) = starter_and_platform(&dir);
        let own = starter.command_bash(FIRST, "tidy-downloads").unwrap();
        let waiting = dir.join(format!(
            "support/bash/commands/.removing/{SECOND}.app/Contents/MacOS/bash"
        ));
        let stray = dir.join("support/bash/commands/Stray.app/Contents/MacOS/bash");
        for left in [&waiting, &stray] {
            fs::create_dir_all(left.parent().unwrap()).unwrap();
            fs::write(left, b"an archived bash").unwrap();
        }
        let script = dir.join("bin/by-own-bundle");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, format!("#!{}\necho\n", own.display())).unwrap();
        let plain = dir.join("bin/plain");
        fs::write(&plain, b"#!/bin/sh\necho\n").unwrap();
        let refused = |program: &Path| {
            matches!(
                starter.program(FIRST, program, &protection, cwd, false),
                Program::Refused | Program::Apart
            )
        };
        assert!(!refused(&own) && !refused(&script) && !refused(&plain));
        assert!(refused(&waiting) && refused(&stray));

        // As an earlier release left one: the bundle's program carries only its own signature.
        let bundle = dir.join(format!("support/bash/commands/{FIRST}.app"));
        let seal = bundle.join("Contents/_CodeSignature");
        fs::rename(&seal, dir.join("seal")).unwrap();
        assert!(refused(&own) && refused(&script) && !refused(&plain));
        let mixed = dir.join(format!(
            "support/bash/COMMANDS/{FIRST}.app/Contents/MacOS/bash"
        ));
        assert_eq!(refused(&mixed), mixed.exists());
        fs::rename(dir.join("seal"), &seal).unwrap();
        assert!(!refused(&own));

        // While none can be signed, a sound one is refused too.
        platform.signing_fails.store(true, Ordering::SeqCst);
        assert_eq!(starter.command_bash(FIRST, "tidy-everything"), None);
        assert!(refused(&own) && refused(&script) && !refused(&plain));

        let protected = home.join("Documents/link");
        fs::create_dir_all(protected.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&script, &protected).unwrap();
        assert!(!refused(&protected));
        assert!(matches!(
            starter.program(SECOND, &protected, &protection, cwd, false),
            Program::Protected(_)
        ));
        // With Overcoil's access the link is read, and where it leads is judged.
        assert_eq!(
            starter.program(SECOND, &protected, &protection, cwd, true),
            Program::Refused
        );
        assert!(!outside_overcoils(&starter, &protected, &protection));
        let by_protected = dir.join("bin/by-protected");
        fs::write(&by_protected, format!("#!{}\necho\n", protected.display())).unwrap();
        assert!(!outside_overcoils(&starter, &by_protected, &protection));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_program_starts_outside_overcoils_bundles_only_when_it_and_its_interpreter_do() {
        let dir = scratch("outside");
        let starter = starter(&dir);
        let home = dir.join("home");
        let inside = dir.join("Overcoil.app/Contents/MacOS/tool");
        fs::create_dir_all(inside.parent().unwrap()).unwrap();
        fs::write(&inside, b"#!/bin/sh\n").unwrap();
        let bundled_bash = dir.join("Overcoil.app/Contents/Resources/bash/bash");
        let elsewhere = dir.join("Other.app/Contents/MacOS/tool");
        fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
        fs::write(&elsewhere, b"#!/bin/sh\n").unwrap();
        let script = |name: &str, text: String| {
            let path = dir.join(name);
            fs::write(&path, text).unwrap();
            path
        };
        let plain = script("plain", "#!/bin/sh\necho\n".to_owned());
        let binary = script("binary", "\u{7f}ELF".to_owned());
        let by_bundled_bash = script("by-bash", format!("#!{}\necho\n", bundled_bash.display()));
        let linked = dir.join("linked");
        std::os::unix::fs::symlink(&inside, &linked).unwrap();
        let linked_bash = dir.join("linked-bash");
        std::os::unix::fs::symlink(&bundled_bash, &linked_bash).unwrap();
        let by_linked_bash = script(
            "by-linked-bash",
            format!("#!{} -e\n", linked_bash.display()),
        );
        for (program, outside) in [
            (&plain, true),
            (&binary, true),
            (&elsewhere, true),
            (&inside, false),
            (&bundled_bash, false),
            (&linked, false),
            (&linked_bash, false),
            (&by_bundled_bash, false),
            (&by_linked_bash, false),
            // A program that can't be read can't be placed.
            (&dir.join("missing"), false),
        ] {
            assert_eq!(
                outside_overcoils(&starter, program, &Protection::builtin(&home)),
                outside,
                "{}",
                program.display()
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_copy_is_written_at_start_without_the_bundles_attributes_and_with_its_modes() {
        let dir = scratch("written");
        let starter = starter(&dir);
        let copy = dir.join("support/bash/bash");
        assert_eq!(fs::read(&copy).unwrap(), b"the bundled bash");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&copy), 0o755);
        assert_eq!(mode(&dir.join("support/bash")), 0o700);
        assert_eq!(starter.bash_copy(), Some(copy));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copy_that_differs_is_written_again_and_one_that_cant_be_is_no_copy() {
        let dir = scratch("differs");
        let starter = starter(&dir);
        let copy = dir.join("support/bash/bash");
        fs::write(&copy, b"something else").unwrap();
        assert_eq!(starter.bash_copy(), Some(copy.clone()));
        assert_eq!(fs::read(&copy).unwrap(), b"the bundled bash");
        // A link to the bundle's own Bash has its hash, and is still no copy: it would start
        // the bundle's.
        fs::remove_file(&copy).unwrap();
        std::os::unix::fs::symlink(dir.join("Overcoil.app/Contents/Resources/bash/bash"), &copy)
            .unwrap();
        fs::set_permissions(dir.join("support/bash"), fs::Permissions::from_mode(0o500)).unwrap();
        assert_eq!(starter.bash_copy(), None);
        fs::set_permissions(dir.join("support/bash"), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(starter.bash_copy(), Some(copy.clone()));
        assert!(
            !fs::symlink_metadata(&copy)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_runtime_without_a_bundled_bash_has_no_copy() {
        let dir = scratch("none");
        let starter = Starter::new(Arc::new(Hashing::default()), &dir.join("support"), None);
        assert_eq!(starter.bash_copy(), None);
        assert!(!dir.join("support/bash/bash").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_path_is_in_an_own_bundle_when_any_app_folder_above_it_is_signed_by_the_team() {
        let dir = scratch("bundle");
        let starter = starter(&dir);
        let inside = dir.join("Overcoil.app/Contents/Helpers/overcoil");
        assert!(starter.in_own_bundle(&inside));
        assert!(starter.in_own_bundle(&dir.join("Other.app/Contents/Overcoil.APP/x")));
        assert!(!starter.in_own_bundle(&dir.join("Other.app/Contents/MacOS/other")));
        assert!(!starter.in_own_bundle(&dir.join("Overcoil.app")));
        assert!(!starter.in_own_bundle(&dir.join(".app/x")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_scripts_interpreter_is_read_from_its_first_line() {
        let dir = scratch("interpreter");
        let script = dir.join("script");
        let cases: [(&[u8], Option<PathBuf>); 6] = [
            (b"#!/bin/sh -e\necho", Some(PathBuf::from("/bin/sh"))),
            (
                b"#! \t/usr/bin/env python3\n",
                Some(PathBuf::from("/usr/bin/env")),
            ),
            (b"#!tools/run\n", Some(dir.join("tools/run"))),
            (b"#!\n", None),
            (b"\x7fELF", None),
            (b"", None),
        ];
        for (bytes, expected) in cases {
            fs::write(&script, bytes).unwrap();
            assert_eq!(interpreter(&script, &dir).unwrap(), expected, "{bytes:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
