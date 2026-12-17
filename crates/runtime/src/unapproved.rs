//! Runs without approval (`spec/policy/approval.md`, commands that need no approval,
//! `spec/decisions/0025-start-runs-without-approval-disclaimed-from-outside-the-bundle.md` and
//! `spec/decisions/0028-give-each-command-its-own-privacy-identity.md`).
//!
//! A command needs no approval for a run when it uses nothing Overcoil adds, read from its file,
//! the runtime's records and the run's prepared invocation, and never from what a client says.
//! [`uses_nothing_added`] reads the conditions the file and the records settle; the gates read
//! the prepared invocation's ([`crate::gates`]). Such a run is started with its responsibility
//! disclaimed, from a program outside every bundle Overcoil's team signed, so macOS's privacy
//! checks judge it as itself and Overcoil's Full Disk Access reaches none of it; a Bash run starts
//! from its command's own bundle, so a grant the person gives one command's runs reaches no other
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
use std::sync::{Arc, Mutex, PoisonError};

use overcoil_catalogue::{Catalogue, Composition, Entry};
use overcoil_engine::locations::{self, Location, Placed, Protection};
use overcoil_engine::paths;
use overcoil_engine::process::DisclaimedSpawn;
use overcoil_format::v2::{self, Kind};
use overcoil_format::{ArgvElement, Command, Cwd, Document, EnvValue, Parameter, Risk, Runner};
use overcoil_protocol::envelope::{NextStep, ProtocolError};
use overcoil_protocol::ops::{Capability, CatalogueState, ClientKind};
use serde_json::json;

use crate::chain::ChainView;
use crate::error;
use crate::gates::NamedBy;
use crate::runtime_log::{Failure, RuntimeLog, UnapprovedBundle};
use crate::settings_file::resolve::Context;
use crate::settings_file::safety::in_force_bool;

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
    /// Makes `to`, which doesn't exist, a clone of the file `from`, with its bytes and mode: on
    /// macOS an APFS clone, which shares its blocks and keeps its signature.
    fn clone_file(&self, from: &Path, to: &Path) -> io::Result<()>;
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

/// The copy of the bundled Bash's executable a command's bundle clones, under the support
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

/// What every command bundle's identifier starts with; the command id follows.
pub const IDENTIFIER_PREFIX: &str = "dev.overcoil.run.";

/// The identifier of a command's bundle, by which macOS keeps the privacy grants of its runs
/// without approval.
pub fn bundle_identifier(command_id: &str) -> String {
    format!("{IDENTIFIER_PREFIX}{command_id}")
}

/// The program inside a command's bundle, the clone of the copy.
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
/// Bash, the copy of it each command's bundle clones, and the folder of those bundles.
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

    /// The copy each command's bundle clones, once its code directory hash is the bundled Bash's;
    /// it is written again when it isn't, and none answers when it still isn't, or isn't a
    /// regular file of its own. Nothing starts it: a run without approval starts its command's
    /// bundle ([`Self::command_bash`]).
    pub fn bash_copy(&self) -> Option<PathBuf> {
        let wanted = self.wanted()?;
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        self.bash_copy_held(&wanted)
    }

    /// The bundled Bash's code directory hash, which the copy and every clone must have.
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
    /// starts in place of the bundled Bash: the clone inside the command's own bundle
    /// (decision 0028). The bundle's `Info.plist` and its clone of the copy are each written
    /// beside their place and renamed into it when absent or different, so the answer is a
    /// bundle whose `Info.plist` is the one [`info_plist`] writes and whose program's code
    /// directory hash is the bundled Bash's. None when it can't be made so, or while an earlier
    /// bundle of the command still waits for its privacy records to be removed: such a run
    /// needs approval.
    pub fn command_bash(&self, command_id: &str, name: &str) -> Option<PathBuf> {
        if !is_command_id(command_id) {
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
        let copy = self.bash_copy_held(&wanted)?;
        match self.write_bundle_held(command_id, name, &copy, &wanted) {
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

    /// Writes the bundle of `command_id` where it differs from what it should hold and answers
    /// its program once it holds that.
    fn write_bundle_held(
        &self,
        command_id: &str,
        name: &str,
        copy: &Path,
        wanted: &[u8],
    ) -> io::Result<PathBuf> {
        private_dir(&self.bundles)?;
        let bundle = self.bundles.join(format!("{command_id}.app"));
        let contents = bundle.join("Contents");
        let program_dir = contents.join("MacOS");
        for dir in [&bundle, &contents, &program_dir] {
            real_dir(dir)?;
        }
        let plist = contents.join("Info.plist");
        let expected = info_plist(command_id, name);
        if !regular_with(&plist, expected.as_bytes()) {
            replace(&plist, |temporary| {
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o644)
                    .open(temporary)?;
                file.write_all(expected.as_bytes())?;
                file.sync_all()
            })?;
        }
        let program = BUNDLE_PROGRAM
            .iter()
            .fold(bundle.clone(), |path, part| path.join(part));
        if !self.holds_bash(&program, wanted) {
            replace(&program, |temporary| {
                self.platform.clone_file(copy, temporary)?;
                fs::set_permissions(temporary, fs::Permissions::from_mode(0o755))
            })?;
        }
        if regular_with(&plist, expected.as_bytes()) && self.holds_bash(&program, wanted) {
            Ok(program)
        } else {
            Err(io::Error::other("the bundle changed while it was written"))
        }
    }

    /// Whether `path` is a regular file of its own whose code directory hash is `wanted`. A link
    /// would start whatever it names, the bundle's own Bash included.
    fn holds_bash(&self, path: &Path, wanted: &[u8]) -> bool {
        fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
            && self
                .platform
                .code_directory_hash(path)
                .is_some_and(|hash| hash == wanted)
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
    /// `Info.plist` isn't the runtime's, or that can't be made so, has nothing to start.
    pub fn programs(&self) -> Vec<crate::privacy::Program> {
        let mut programs = Vec::new();
        let Some(wanted) = self.wanted() else {
            return programs;
        };
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(copy) = self.bash_copy_held(&wanted) else {
            return programs;
        };
        programs.push(crate::privacy::Program {
            path: copy.clone(),
            command_id: None,
            start: Some(copy.clone()),
        });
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
            let start =
                name.and_then(|name| self.write_bundle_held(&id, &name, &copy, &wanted).ok());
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
        // A link would start whatever it names, the bundle's own Bash included.
        let regular = fs::symlink_metadata(&self.copy).is_ok_and(|meta| meta.file_type().is_file());
        regular
            && self
                .platform
                .code_directory_hash(&self.copy)
                .is_some_and(|hash| hash == wanted)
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

    /// Whether a program started disclaimed from `executable` would be judged as itself: the
    /// executable with its links resolved, and the interpreter its `#!` line names, lie outside
    /// every application bundle Overcoil's team signed and outside every location `protection`
    /// holds in force (decision 0025). macOS judges a disclaimed process by the bundle holding
    /// the program it starts as, so one starting from inside Overcoil's would still carry its
    /// Full Disk Access. A program that can't be placed or read answers false.
    pub fn outside_own_bundles(
        &self,
        executable: &Path,
        protection: &Protection,
        cwd: &Path,
    ) -> bool {
        let Ok(resolved) = locations::place(executable, protection) else {
            return false;
        };
        if resolved.location.is_some() || self.in_own_bundle(&resolved.path) {
            return false;
        }
        match interpreter(&resolved.path, cwd) {
            Ok(None) => true,
            Ok(Some(interpreter)) => locations::place(&interpreter, protection)
                .is_ok_and(|placed| !self.in_own_bundle(&placed.path)),
            Err(_) => false,
        }
    }

    /// Whether a program started from `executable`, for a run of the command `command_id`, would
    /// start from another command's bundle: the executable with its links resolved, or the
    /// interpreter its `#!` line names, lies inside a `<other id>.app` folder of
    /// `<support>/bash/commands`, or inside any bundle waiting under its `.removing` folder.
    /// macOS would name such a run by that other command's identifier and give it that command's
    /// grants, so a run without approval starts only from its own command's bundle. A program
    /// that can't be placed or read answers false here; [`Self::outside_own_bundles`] refuses it.
    pub fn in_other_commands_bundle(
        &self,
        command_id: &str,
        executable: &Path,
        protection: &Protection,
        cwd: &Path,
    ) -> bool {
        let Ok(resolved) = locations::place(executable, protection) else {
            return false;
        };
        if self.in_other_bundle(command_id, &resolved.path) {
            return true;
        }
        match interpreter(&resolved.path, cwd) {
            Ok(Some(interpreter)) => locations::place(&interpreter, protection)
                .is_ok_and(|placed| self.in_other_bundle(command_id, &placed.path)),
            _ => false,
        }
    }

    /// Whether the resolved path `path` lies inside a bundle of `<support>/bash/commands` other
    /// than `command_id`'s own, or inside one waiting under its `.removing` folder.
    pub fn in_other_bundle(&self, command_id: &str, path: &Path) -> bool {
        let Ok(bundles) = fs::canonicalize(&self.bundles) else {
            return false;
        };
        let removing = bundles.join(REMOVING);
        let own = format!("{command_id}.app");
        path.ancestors().skip(1).any(|ancestor| {
            let Some(name) = ancestor.file_name().and_then(|name| name.to_str()) else {
                return false;
            };
            if !name.to_ascii_lowercase().ends_with(".app") {
                return false;
            }
            match ancestor.parent() {
                Some(parent) if parent == bundles => name != own,
                Some(parent) => parent == removing,
                None => false,
            }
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
    /// whose `Info.plist` is the one the runtime writes. Its program keeps the bundled Bash's
    /// signature, but macOS names it by the command's identifier, never by Overcoil's, so it
    /// isn't one of Overcoil's own bundles (decision 0029).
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

/// The safety key that decides whether a saved secret reference needs approval (condition 1).
pub const NEEDED_WHEN_SECRET: &str = "approval.needed_when.secret";
/// The safety key that decides whether being on a button needs approval (condition 4).
pub const NEEDED_WHEN_BUTTON: &str = "approval.needed_when.button";
/// The safety key that decides whether `risk: confirm` needs approval as `destructive` does.
pub const NEEDED_WHEN_RISK_CONFIRM: &str = "approval.needed_when.risk_confirm";
/// The safety key that makes every command need approval.
pub const NEEDED_WHEN_ALWAYS: &str = "approval.needed_when.always";
/// The safety key that decides whether a declined version is refused where it would otherwise
/// need no approval.
pub const DECLINE_BLOCKS: &str = "approval.decline_blocks_runs_without_approval";

/// What the approval keys in force decide of the conditions for one command and one requester
/// (`spec/policy/approval.md`, the approval settings; `spec/storage/settings.json`): each read
/// from the chain records the deciding transaction verified, as their latest `setting_change`
/// records or their defaults, never from the settings file. The defaults are the rules as they
/// stand without a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Needs {
    /// A saved secret reference needs approval (condition 1).
    pub secret: bool,
    /// A button the command is on, and a request from a button, needs approval (condition 4).
    pub button: bool,
    /// `risk: confirm` needs approval, as `risk: destructive` always does (condition 7).
    pub risk_confirm: bool,
    /// Every command needs approval, whatever it uses.
    pub always: bool,
    /// A version the person declined never runs without approval.
    pub decline_blocks: bool,
}

impl Needs {
    /// The values in force for `command_id` in the folder named `folder`, for a run `principal`
    /// requests: a principal with an enrollment is the client scope named by its enrollment's
    /// name, and none, or one without an enrollment, as the app's, is no client's. A key the chain
    /// can't answer reads as its strictest value, so nothing it holds loosens by default.
    pub fn in_force(
        chain: &ChainView<'_>,
        command_id: &str,
        folder: Option<&str>,
        principal: Option<&str>,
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
            secret: read(NEEDED_WHEN_SECRET),
            button: read(NEEDED_WHEN_BUTTON),
            risk_confirm: read(NEEDED_WHEN_RISK_CONFIRM),
            always: read(NEEDED_WHEN_ALWAYS),
            decline_blocks: read(DECLINE_BLOCKS),
        }
    }

    /// [`Needs::in_force`] for a catalogue entry's command, in its own folder.
    pub fn of_entry(chain: &ChainView<'_>, entry: &Entry, principal: Option<&str>) -> Self {
        Self::in_force(
            chain,
            entry.id.as_deref().unwrap_or_default(),
            Some(&entry.root.name),
            principal,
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
    /// Every command and full-file revision a rejection note is on: the versions the person
    /// declined, which never run without approval.
    pub declined: &'a BTreeSet<(String, String)>,
}

/// Whether the command uses nothing Overcoil adds, as far as its file and the runtime's records
/// say (`spec/policy/approval.md`, conditions 1 to 4 and 7): its `env` references no secret, it names
/// no profile, its file has no `schedule`, and it is on no button: its file has no `buttons`,
/// the export manifest has no row for it, no key record names it, and the run's requester is no
/// button's principal, of kind `raycast` or `stream_deck`, and its `risk` isn't `destructive`,
/// each as the approval keys in force, `needs`, keep it. The run's invocation, condition 6, is
/// the gates' to read once it is prepared.
pub(crate) fn uses_nothing_added(
    command: &Command,
    command_id: &str,
    chain: &ChainView<'_>,
    principal_id: &str,
    unapproved: &Unapproved<'_>,
    needs: &Needs,
) -> bool {
    file_uses_nothing_added(command, command_id, unapproved, needs)
        && !button_requester(chain, principal_id, needs)
}

/// Whether the run's requester is a button's principal, of kind `raycast` or `stream_deck`, while
/// a button needs approval (condition 4).
fn button_requester(chain: &ChainView<'_>, principal_id: &str, needs: &Needs) -> bool {
    needs.button
        && chain.enrollment(principal_id).is_some_and(|enrollment| {
            crate::gates::button_of(enrollment.payload.client_kind).is_some()
        })
}

/// Condition 8, the requester's: a run an agent's principal, of kind `mcp`, requests runs
/// without approval only while the person's grant of `runs.without_approval` to it is in force
/// (`spec/policy/approval.md`, commands that need no approval). The app, the command-line tool
/// and every other kind need none; a button's kind never gets this far (condition 4).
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

/// Conditions 1 to 4 as the file and the records settle them, leaving out the run's requester:
/// no secret reference, no profile, no `schedule`, no `buttons`, no export manifest row and no
/// key record.
fn file_uses_nothing_added(
    command: &Command,
    command_id: &str,
    unapproved: &Unapproved<'_>,
    needs: &Needs,
) -> bool {
    let frontmatter = &command.frontmatter;
    members_use_nothing_added(
        Members {
            env: frontmatter.env.as_ref(),
            profiles: frontmatter.profiles.as_deref(),
            scheduled: frontmatter.schedule.is_some(),
            buttons: frontmatter.buttons.is_some(),
            risk: frontmatter.risk,
        },
        command_id,
        unapproved,
        needs,
    )
}

/// The members of a file conditions 1 to 4 and 7 read.
struct Members<'a> {
    env: Option<&'a std::collections::BTreeMap<String, EnvValue>>,
    profiles: Option<&'a [String]>,
    scheduled: bool,
    buttons: bool,
    /// Its `risk`: `destructive` always needs approval (condition 7), and `confirm` does while
    /// `approval.needed_when.risk_confirm` is true.
    risk: Risk,
}

impl<'a> Members<'a> {
    fn of_v2(frontmatter: &'a v2::Frontmatter) -> Self {
        Self {
            env: frontmatter.env.as_ref(),
            profiles: frontmatter.profiles.as_deref(),
            scheduled: frontmatter.schedule.is_some(),
            buttons: frontmatter.buttons.is_some(),
            risk: frontmatter.risk,
        }
    }

    /// Conditions 1, 2 and 7, as the approval keys in force keep them: no secret reference while
    /// one needs approval, no profile, no `risk: destructive`, no `risk: confirm` while that needs
    /// approval, and not every command needing approval.
    fn add_nothing(&self, needs: &Needs) -> bool {
        let secret = needs.secret
            && self
                .env
                .into_iter()
                .flatten()
                .any(|(_, value)| matches!(value, EnvValue::Secret(_)));
        let profile = self.profiles.is_some_and(|profiles| !profiles.is_empty());
        let risky = match self.risk {
            Risk::Destructive => true,
            Risk::Confirm => needs.risk_confirm,
            Risk::Low => false,
        };
        !needs.always && !secret && !profile && !risky
    }
}

fn members_use_nothing_added(
    members: Members<'_>,
    command_id: &str,
    unapproved: &Unapproved<'_>,
    needs: &Needs,
) -> bool {
    let on_button = needs.button
        && (members.buttons
            || unapproved.exported.contains(command_id)
            || unapproved.keyed.contains(command_id));
    members.add_nothing(needs) && !members.scheduled && !on_button
}

/// Whether a flow's own file and its run's requester meet conditions 1 to 4 and 7, as
/// [`uses_nothing_added`] reads a command's (`spec/policy/flows.md`, a flow without approval).
pub(crate) fn flow_uses_nothing_added(
    flow: &v2::Command,
    chain: &ChainView<'_>,
    principal_id: &str,
    unapproved: &Unapproved<'_>,
    needs: &Needs,
) -> bool {
    members_use_nothing_added(
        Members::of_v2(&flow.frontmatter),
        &flow.frontmatter.id,
        unapproved,
        needs,
    ) && !button_requester(chain, principal_id, needs)
}

/// Conditions 1, 2 and 7 for a child of a flow, read from its file: its `env` references no secret,
/// it names no profile and its `risk` isn't `destructive`. A sub-flow's own children are read apart from it.
pub(crate) fn child_adds_nothing(document: &Document, needs: &Needs) -> bool {
    match document {
        Document::V1(command) => command_adds_nothing(command, needs),
        Document::V2(command) => frontmatter_adds_nothing(&command.frontmatter, needs),
    }
}

/// Conditions 1, 2 and 7 for a version 2 file, read from its frontmatter.
pub(crate) fn frontmatter_adds_nothing(frontmatter: &v2::Frontmatter, needs: &Needs) -> bool {
    Members::of_v2(frontmatter).add_nothing(needs)
}

/// Conditions 1, 2 and 7 for a version 1 command, or a version 2 work command or service as version
/// 1 reads it.
pub(crate) fn command_adds_nothing(command: &Command, needs: &Needs) -> bool {
    Members {
        env: command.frontmatter.env.as_ref(),
        profiles: command.frontmatter.profiles.as_deref(),
        scheduled: false,
        buttons: false,
        risk: command.frontmatter.risk,
    }
    .add_nothing(needs)
}

/// Whether the version of `command_id` at `revision` is one the person declined, while a decline
/// blocks runs without approval.
pub(crate) fn declined(
    unapproved: &Unapproved<'_>,
    command_id: &str,
    revision: Option<&str>,
    needs: &Needs,
) -> bool {
    needs.decline_blocks
        && revision.is_some_and(|revision| {
            unapproved
                .declined
                .contains(&(command_id.to_owned(), revision.to_owned()))
        })
}

/// Condition 5 for the children `flow` names, read from the files the catalogue holds, at most
/// `depth` flows below it (`spec/policy/flows.md`, a flow without approval): each resolves, meets
/// conditions 1 and 2 and condition 6 as far as its file fixes it among the locations
/// `protection` holds in force ([`child_fixes`]), and isn't a version the person declined, and
/// each sub-flow among them
/// names no step that can make an offer and meets the same for its own children. A flow whose
/// block the coordinator can't plan, a child that doesn't resolve and a depth beyond the bound
/// all need approval. Each child's conditions read the approval keys in force for it, in its own
/// folder, for the run's requester `principal`.
#[expect(
    clippy::too_many_arguments,
    reason = "each is a separate fact of the flow's world the conditions read"
)]
pub(crate) fn children_need_nothing(
    flow: &v2::Command,
    composition: &Composition,
    catalogue: &Catalogue,
    unapproved: &Unapproved<'_>,
    chain: &ChainView<'_>,
    principal: Option<&str>,
    protection: &Protection,
    depth: usize,
) -> bool {
    let Ok(plan) = crate::flows::plan::plan(flow) else {
        return false;
    };
    plan.children().iter().all(|child| {
        let Some(member) = composition.resolve(child) else {
            return false;
        };
        let present = catalogue
            .by_id(child)
            .into_iter()
            .find(|entry| entry.is_present());
        let revision = present.and_then(|entry| entry.full_file_revision.clone());
        let needs = Needs::in_force(
            chain,
            child,
            present.map(|entry| entry.root.name.as_str()),
            principal,
        );
        if !child_adds_nothing(&member.document, &needs)
            || declined(unapproved, child, revision.as_deref(), &needs)
            || child_fixes(&member.document, protection, unapproved.starter)
        {
            return false;
        }
        match &member.document {
            Document::V2(command) if command.kind == Kind::Flow => {
                depth > 0
                    && !makes_offers(command)
                    && children_need_nothing(
                        command,
                        composition,
                        catalogue,
                        unapproved,
                        chain,
                        principal,
                        protection,
                        depth - 1,
                    )
            }
            _ => true,
        }
    })
}

/// Whether a flow names a step that can make an offer, `person: offer` or `detach`: an offer
/// holds the generation its flow pinned, so a flow without approval, which pins none, names no
/// such step (`spec/policy/flows.md`, a flow without approval).
pub(crate) fn makes_offers(flow: &v2::Command) -> bool {
    crate::flows::plan::plan(flow).map_or(true, |plan| {
        plan.steps
            .iter()
            .any(|step| step.detach.is_some() || step.person == Some(v2::Person::Offer))
    })
}

/// Whether a catalogue entry's command needs approval, as `command.list` and `command.show`
/// report it in `needs_approval` (`spec/protocol/operations.md`, approval and provenance): none
/// for a file that isn't present and valid, so a broken file is never said to need nothing;
/// otherwise false exactly when its current file meets conditions 1 to 4 and 7 as the gates read them
/// for a requester that is no button's, the version isn't one the person declined, and this
/// runtime can start a run without approval at all (`unapproved` is some). A flow needs none when
/// it meets the same and condition 5 holds as its children's files in `world`, the composition and
/// the catalogue, settle it; a service always needs approval, since it runs only in a flow's
/// scope. Condition 6 counts as far as the file fixes it among the locations `protection` holds in
/// force ([`fixed_by_file`]); the rest of it belongs to a run's prepared invocation, so the gate still
/// decides each run. Every condition reads the approval keys in force on `chain` for the command
/// in its folder, for no client ([`Needs`]).
pub fn needs_approval(
    entry: &Entry,
    chain: &ChainView<'_>,
    unapproved: Option<&Unapproved<'_>>,
    world: Option<(&Composition, &Catalogue)>,
    protection: &Protection,
) -> Option<bool> {
    if !entry.is_present() || entry.state != CatalogueState::Valid {
        return None;
    }
    let id = entry.id.as_deref()?;
    let needs = Needs::of_entry(chain, entry, None);
    let view;
    let command = match (&entry.command, &entry.version_2) {
        (Some(command), _) => command,
        (None, Some(command)) if command.kind == Kind::Work => {
            view = command.version_1()?;
            &view
        }
        (None, Some(flow)) if flow.kind == Kind::Flow => {
            let Some((unapproved, (composition, catalogue))) = unapproved.zip(world) else {
                return Some(true);
            };
            let needs_nothing =
                !declined(unapproved, id, entry.full_file_revision.as_deref(), &needs)
                    && members_use_nothing_added(
                        Members::of_v2(&flow.frontmatter),
                        id,
                        unapproved,
                        &needs,
                    )
                    && !makes_offers(flow)
                    && children_need_nothing(
                        flow,
                        composition,
                        catalogue,
                        unapproved,
                        chain,
                        None,
                        protection,
                        overcoil_catalogue::MAX_FLOW_DEPTH as usize,
                    );
            return Some(!needs_nothing);
        }
        (None, Some(_)) => return Some(true),
        (None, None) => return None,
    };
    let Some(unapproved) = unapproved else {
        return Some(true);
    };
    let version_2 = entry
        .version_2
        .as_ref()
        .and_then(|command| command.frontmatter.params.as_deref());
    Some(
        declined(unapproved, id, entry.full_file_revision.as_deref(), &needs)
            || !file_uses_nothing_added(command, id, unapproved, &needs)
            || fixed_by_file(command, version_2, protection, unapproved.starter).is_some(),
    )
}

/// What a command's file alone settles of condition 6 (`spec/policy/approval.md`, what the file
/// fixes): the first path its file fixes for every run that lies in a protected location, or an
/// executable it names by an absolute path that lies in an application bundle Overcoil's team
/// signed and isn't the bundled Bash, or in another command's bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fixed {
    /// A path the file fixes lies in this protected location.
    Location { location: Location, by: NamedBy },
    /// The executable the file names by an absolute path lies in a bundle Overcoil's team signed.
    Bundle,
    /// The executable the file names by an absolute path lies in another command's bundle, which
    /// only that command's runs start from.
    OtherCommand,
    /// The protected-location registry didn't parse, or the folders added to it can't be known,
    /// so no path the file fixes can be placed.
    Unplaced,
}

/// What `command`'s file fixes of condition 6, its version 2 declarations `version_2` included
/// when it has them, among the locations `protection` holds in force for the login user: in
/// order, the working
/// directory its `cwd` names, an `argv` executable written as an absolute path, then each `path`
/// parameter's default, resolved against that working directory, and each version 2 `path`
/// parameter whose every `within` root lies in a protected location, since every value it binds
/// does. Each path is placed as `spec/environment/baseline.md` places one, so nothing inside a
/// protected location is read. None when the file fixes nothing there; a path bound at run time,
/// the `PATH` search and a `#!` line are the gate's to read.
pub fn fixed_by_file(
    command: &Command,
    version_2: Option<&[v2::Parameter]>,
    protection: &Protection,
    starter: &Starter,
) -> Option<Fixed> {
    let home = protection.home();
    let at = |by: NamedBy, path: &Path| match locations::place(path, protection) {
        Err(_) => Err(Fixed::Unplaced),
        Ok(Placed {
            location: Some(location),
            ..
        }) => Err(Fixed::Location { location, by }),
        Ok(placed) => Ok(placed.path),
    };
    let fixed = (|| {
        let cwd = match workspace_path(&command.frontmatter.cwd, home) {
            Some(cwd) => at(NamedBy::WorkingDirectory, &cwd)?,
            // A workspace this Mac hasn't configured leaves every run unprepared.
            None => return Ok(()),
        };
        if command.run.runner == Runner::Argv
            && let Some(ArgvElement::Literal(program)) = command.run.argv.first()
            && program.starts_with('/')
        {
            let placed = at(NamedBy::Executable, Path::new(program))?;
            if starter.in_other_bundle(&command.frontmatter.id, &placed) {
                return Err(Fixed::OtherCommand);
            }
            if !starter.is_bundled_bash(&placed) && starter.in_own_bundle(&placed) {
                return Err(Fixed::Bundle);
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
                    NamedBy::Input(name.clone()),
                    &paths::resolve_input(&cwd, default),
                )?;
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
            let mut placed = roots.iter().map(|root| {
                workspace_path(root, home).map(|root| locations::place(&root, protection))
            });
            let first = match placed.next() {
                Some(Some(Ok(Placed {
                    location: Some(location),
                    ..
                }))) => location,
                Some(Some(Err(_))) => return Err(Fixed::Unplaced),
                _ => continue,
            };
            let every = placed.all(|root| {
                matches!(
                    root,
                    Some(Ok(Placed {
                        location: Some(_),
                        ..
                    }))
                )
            });
            if every {
                return Err(Fixed::Location {
                    location: first,
                    by: NamedBy::Input(name.clone()),
                });
            }
        }
        Ok(())
    })();
    fixed.err()
}

/// The folder a `cwd`, or a `within` root written as one, names for the login user whose home
/// folder is `home`, as written and before any link is resolved; none for a workspace this Mac
/// hasn't configured.
fn workspace_path(cwd: &Cwd, home: &Path) -> Option<PathBuf> {
    match cwd {
        Cwd::Absolute(path) => Some(PathBuf::from(path)),
        Cwd::Workspace { workspace, path } if workspace == "home" => Some(home.join(path)),
        Cwd::Workspace { .. } => None,
    }
}

/// Whether a child's file fixes a protected location or Overcoil's bundle into its runs, whatever
/// its step binds (`spec/policy/flows.md`, a flow without approval): [`fixed_by_file`] of a version
/// 1 command or a version 2 work command, and nothing of a sub-flow, whose own children are read
/// apart from it.
pub(crate) fn child_fixes(document: &Document, protection: &Protection, starter: &Starter) -> bool {
    match document {
        Document::V1(command) => fixed_by_file(command, None, protection, starter).is_some(),
        Document::V2(command) if command.kind != Kind::Flow => {
            command.version_1().is_some_and(|view| {
                fixed_by_file(
                    &view,
                    command.frontmatter.params.as_deref(),
                    protection,
                    starter,
                )
                .is_some()
            })
        }
        Document::V2(_) => false,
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
    /// command's; counts its clones and records the bundles it forgets.
    #[derive(Default)]
    struct Hashing {
        hashes: AtomicUsize,
        clones: AtomicUsize,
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
            // A command's bundle keeps the bundled Bash's signature, as on macOS.
            bundle
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("Overcoil"))
                || fs::read_to_string(bundle.join("Contents/Info.plist"))
                    .is_ok_and(|plist| plist.contains(IDENTIFIER_PREFIX))
        }

        fn clone_file(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.clones.fetch_add(1, Ordering::SeqCst);
            if to.exists() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::copy(from, to).map(|_| ())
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

    #[test]
    fn a_bundle_is_kept_across_revisions_and_written_again_only_where_it_differs() {
        let dir = scratch("bundle-reuse");
        let (starter, platform) = starter_and_platform(&dir);
        let program = starter.command_bash(FIRST, "tidy-downloads").unwrap();
        let plist = program
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("Info.plist");
        assert_eq!(platform.clones.load(Ordering::SeqCst), 1);
        // A later revision runs from the same bundle, cloned once.
        assert_eq!(
            starter.command_bash(FIRST, "tidy-downloads"),
            Some(program.clone())
        );
        assert_eq!(platform.clones.load(Ordering::SeqCst), 1);
        // A renamed command keeps its identifier; its bundle's name follows the file.
        assert_eq!(
            starter.command_bash(FIRST, "tidy-everything"),
            Some(program.clone())
        );
        assert_eq!(
            fs::read_to_string(&plist).unwrap(),
            info_plist(FIRST, "tidy-everything")
        );
        assert_eq!(platform.clones.load(Ordering::SeqCst), 1);
        // A clone that no longer holds the bundled Bash is cloned again, and so is a link in
        // its place, which would start whatever it names.
        fs::write(&program, b"something else").unwrap();
        assert_eq!(
            starter.command_bash(FIRST, "tidy-everything"),
            Some(program.clone())
        );
        assert_eq!(fs::read(&program).unwrap(), b"the bundled bash");
        fs::remove_file(&program).unwrap();
        std::os::unix::fs::symlink(
            dir.join("Overcoil.app/Contents/Resources/bash/bash"),
            &program,
        )
        .unwrap();
        assert_eq!(
            starter.command_bash(FIRST, "tidy-everything"),
            Some(program.clone())
        );
        assert!(
            fs::symlink_metadata(&program)
                .unwrap()
                .file_type()
                .is_file()
        );
        assert_eq!(platform.clones.load(Ordering::SeqCst), 3);
        // An Info.plist that names another identifier is written again.
        fs::write(&plist, info_plist(SECOND, "tidy-everything")).unwrap();
        assert_eq!(
            starter.command_bash(FIRST, "tidy-everything"),
            Some(program.clone())
        );
        assert_eq!(
            fs::read_to_string(&plist).unwrap(),
            info_plist(FIRST, "tidy-everything")
        );
        // A bundle folder that is a link is replaced by a folder of its own.
        let bundle = dir.join(format!("support/bash/commands/{SECOND}.app"));
        let elsewhere = dir.join("elsewhere.app");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &bundle).unwrap();
        let second = starter.command_bash(SECOND, "print-message").unwrap();
        assert!(fs::symlink_metadata(&bundle).unwrap().is_dir());
        assert!(second.starts_with(&bundle));
        assert!(fs::read_dir(&elsewhere).unwrap().next().is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_bundle_is_cloned_again_when_the_bundled_bash_changes() {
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
            "the copy it clones is written first"
        );
        assert_eq!(platform.clones.load(Ordering::SeqCst), 2);
        // A bundle that can't be written leaves the run needing approval.
        let commands = dir.join("support/bash/commands");
        fs::write(&program, b"something else").unwrap();
        fs::set_permissions(program.parent().unwrap(), fs::Permissions::from_mode(0o500)).unwrap();
        assert_eq!(starter.command_bash(FIRST, "tidy-downloads"), None);
        fs::set_permissions(program.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(starter.command_bash(FIRST, "tidy-downloads"), Some(program));
        assert!(commands.is_dir());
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

    #[test]
    fn a_commands_bundle_isnt_one_of_overcoils_own_while_its_info_plist_is_the_runtimes() {
        let dir = scratch("bundle-own");
        let starter = starter(&dir);
        let program = starter.command_bash(FIRST, "tidy-downloads").unwrap();
        let home = dir.join("home");
        assert!(!starter.in_own_bundle(&program));
        assert!(starter.outside_own_bundles(&program, &Protection::builtin(&home), Path::new("/")));
        let script = dir.join("script");
        fs::write(&script, format!("#!{}\n", program.display())).unwrap();
        assert!(starter.outside_own_bundles(&script, &Protection::builtin(&home), Path::new("/")));
        // One whose Info.plist names anything else is judged by its signature, which is the
        // bundled Bash's, and so counts as Overcoil's.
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
        assert!(!starter.outside_own_bundles(
            &program,
            &Protection::builtin(&home),
            Path::new("/")
        ));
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
        // Its own bundle's program is its own; the other command's isn't, nor is a link to it,
        // nor a script whose `#!` line names it.
        assert!(!starter.in_other_commands_bundle(FIRST, &first, &Protection::builtin(&home), cwd));
        assert!(starter.in_other_commands_bundle(FIRST, &second, &Protection::builtin(&home), cwd));
        assert!(starter.in_other_commands_bundle(SECOND, &first, &Protection::builtin(&home), cwd));
        let link = dir.join("linked");
        std::os::unix::fs::symlink(&second, &link).unwrap();
        assert!(starter.in_other_commands_bundle(FIRST, &link, &Protection::builtin(&home), cwd));
        let script = dir.join("script");
        fs::write(&script, format!("#!{} -e\n", second.display())).unwrap();
        assert!(starter.in_other_commands_bundle(FIRST, &script, &Protection::builtin(&home), cwd));
        let own_script = dir.join("own-script");
        fs::write(&own_script, format!("#!{}\n", first.display())).unwrap();
        assert!(!starter.in_other_commands_bundle(
            FIRST,
            &own_script,
            &Protection::builtin(&home),
            cwd
        ));
        // Any other folder named like a bundle in the folder counts, and so does a bundle
        // waiting for its records to be removed, its own included.
        let stray = dir.join("support/bash/commands/Stray.app/Contents/MacOS/tool");
        fs::create_dir_all(stray.parent().unwrap()).unwrap();
        fs::write(&stray, b"#!/bin/sh\n").unwrap();
        assert!(starter.in_other_commands_bundle(FIRST, &stray, &Protection::builtin(&home), cwd));
        let waiting = dir.join(format!(
            "support/bash/commands/.removing/{FIRST}.app/Contents/MacOS/bash"
        ));
        fs::create_dir_all(waiting.parent().unwrap()).unwrap();
        fs::write(&waiting, b"the bundled bash").unwrap();
        assert!(starter.in_other_commands_bundle(
            FIRST,
            &waiting,
            &Protection::builtin(&home),
            cwd
        ));
        // Outside the folder, nothing is another command's.
        let plain = dir.join("plain");
        fs::write(&plain, b"#!/bin/sh\n").unwrap();
        assert!(!starter.in_other_commands_bundle(FIRST, &plain, &Protection::builtin(&home), cwd));
        assert!(!starter.in_other_commands_bundle(
            FIRST,
            &dir.join("missing"),
            &Protection::builtin(&home),
            cwd
        ));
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

    #[test]
    fn a_program_starts_outside_overcoils_bundles_only_when_it_and_its_interpreter_do() {
        let dir = scratch("outside");
        let starter = starter(&dir);
        let home = dir.join("home");
        let cwd = Path::new("/");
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
                starter.outside_own_bundles(program, &Protection::builtin(&home), cwd),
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
