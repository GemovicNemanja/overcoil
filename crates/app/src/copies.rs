//! Two copies in the two Applications folders (`spec/storage/layout.md`, one installed copy;
//! decision 0051). `~/Applications/Overcoil.app` and `/Applications/Overcoil.app` are both
//! installed locations (`core::placement`), and a Homebrew cask, a download or `install.sh` can
//! each put a copy in one of them while another copy is in the other. Both would then act as the
//! installed copy on the account's one runtime helper item, one app login item, one command-line
//! link and one Launch Services identifier: each one's status read points the helper's item at
//! itself (`overcoil_platform_macos::background`), and both menu bar apps run at once.
//!
//! So when both folders hold a copy, only one is the installed copy, judged by [`other_is_installed`]:
//!
//! 1. the copy the runtime runs from, when it runs from exactly one of them;
//! 2. otherwise the later version, by `CFBundleShortVersionString` and then `CFBundleVersion`;
//! 3. otherwise the copy in `/Applications`, where the cask, the download's move and
//!    `install.sh` put a copy first.
//!
//! The other one is a second copy. Launched, it hands the person over before anything else
//! ([`hands_over`]): when the copy in the other folder is open or is the installed one, it opens
//! that copy once its own process has ended and quits, so the two never run at once and it
//! touches neither item, the link nor Launch Services. Its `--unregister-background` leaves both
//! items alone and succeeds, so removing it never unregisters the installed copy's items, and its
//! `--claim-background` refuses (`crate::background::launch_command`).
//!
//! What the rule reads is behind [`CopySystem`], so the tests judge every case against a fake.

use std::io;
use std::path::{Path, PathBuf};

use crate::core::placement::SHARED_INSTALLED_LOCATION;
use crate::moving::{APP, BundleVersion, SHARED_FOLDER};

/// The app's executable inside a bundle: a folder without it holds no copy.
const APP_EXECUTABLE: &str = "Contents/MacOS/Overcoil";

/// The runtime helper's executable inside a bundle, which launchd starts from the copy the
/// helper's background item names.
pub const RUNTIME_EXECUTABLE: &str =
    "Contents/Library/LoginItems/OvercoilRuntime.app/Contents/MacOS/OvercoilRuntime";

/// What the rule reads of a copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// Its version, none when its property list can't be read.
    pub version: Option<BundleVersion>,
    /// Whether a process runs its runtime helper's executable.
    pub runtime_runs: bool,
}

/// What judging the copies asks of the platform.
pub trait CopySystem {
    /// Whether anything is at `path`.
    fn exists(&self, path: &Path) -> bool;
    /// The version of the bundle at `bundle`, none when its property list can't be read.
    fn version(&self, bundle: &Path) -> Option<BundleVersion>;
    /// Whether the app is open from the bundle at `bundle`.
    fn open_from(&self, bundle: &Path) -> bool;
    /// Whether a process runs the runtime helper inside the bundle at `bundle`.
    fn runtime_runs_from(&self, bundle: &Path) -> bool;
    /// Opens the app at `app` once the process `pid` has ended.
    fn open_after(&self, pid: u32, app: &Path) -> io::Result<()>;
}

/// The copy in the other Applications folder, as judged from this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherCopy {
    /// Its bundle's folder.
    pub bundle: PathBuf,
    /// Whether its app is open.
    pub open: bool,
    /// Whether it, and not this copy, is the installed copy.
    pub installed: bool,
}

/// The rule: whether the copy at `other` is the installed copy rather than this one, the two
/// being in the two Applications folders, from what was read of each.
pub fn other_is_installed(this_seen: &Seen, other: &Path, other_seen: &Seen) -> bool {
    match (this_seen.runtime_runs, other_seen.runtime_runs) {
        (false, true) => return true,
        (true, false) => return false,
        _ => {}
    }
    if let (Some(ours), Some(theirs)) = (&this_seen.version, &other_seen.version)
        && ours != theirs
    {
        return theirs > ours;
    }
    other == Path::new(SHARED_INSTALLED_LOCATION)
}

/// The other installed location for the copy at `this`: `/Applications/Overcoil.app` for
/// `~/Applications/Overcoil.app` in the login home `home`, and the other way round; none for a
/// copy anywhere else.
pub fn other_location(this: &Path, home: &Path) -> Option<PathBuf> {
    let own = home.join("Applications").join(APP);
    let shared = Path::new(SHARED_FOLDER).join(APP);
    if this == own {
        Some(shared)
    } else if this == shared {
        Some(own)
    } else {
        None
    }
}

/// The copy in the other Applications folder from the copy at `this`, judged; none when this
/// copy is in neither folder or the other folder holds no app.
pub fn other_copy(system: &dyn CopySystem, this: &Path, home: &Path) -> Option<OtherCopy> {
    let other = other_location(this, home)?;
    if !system.exists(&other.join(APP_EXECUTABLE)) {
        return None;
    }
    let seen = |bundle: &Path| Seen {
        version: system.version(bundle),
        runtime_runs: system.runtime_runs_from(bundle),
    };
    let installed = other_is_installed(&seen(this), &other, &seen(&other));
    Some(OtherCopy {
        open: system.open_from(&other),
        installed,
        bundle: other,
    })
}

/// Whether a copy launched beside `other` gives way to it: while it is open, so two never run at
/// once, and while it is the installed copy.
pub fn hands_over(other: &OtherCopy) -> bool {
    other.open || other.installed
}

/// The copy in the other Applications folder and the hand-over to it, as the launch steps reach
/// them (`crate::background::launch_command`).
pub trait OtherCopies {
    /// The copy in the other Applications folder, judged; none when there is none.
    fn other(&self) -> Option<OtherCopy>;
    /// Opens the app at `app` once this process has ended.
    fn hand_over(&self, app: &Path) -> Result<(), String>;
}

/// No other copy: a process with no bundle of the app's, such as a test's, or a platform without
/// one.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoOtherCopy;

impl OtherCopies for NoOtherCopy {
    fn other(&self) -> Option<OtherCopy> {
        None
    }

    fn hand_over(&self, _app: &Path) -> Result<(), String> {
        Err("no other copy of Overcoil to open".to_owned())
    }
}

/// The copies as seen from this process's bundle at `this`, in the login home `home`, through
/// `system`.
pub struct Copies<'a> {
    pub system: &'a dyn CopySystem,
    pub this: PathBuf,
    pub home: PathBuf,
    pub pid: u32,
}

impl OtherCopies for Copies<'_> {
    fn other(&self) -> Option<OtherCopy> {
        other_copy(self.system, &self.this, &self.home)
    }

    fn hand_over(&self, app: &Path) -> Result<(), String> {
        self.system
            .open_after(self.pid, app)
            .map_err(|error| error.to_string())
    }
}

/// `pgrep -f`'s pattern for a process whose command line starts with the executable `path`: the
/// path with every character an extended regular expression gives a meaning escaped.
pub fn process_pattern(path: &Path) -> String {
    let mut pattern = String::from("^");
    for character in path.to_string_lossy().chars() {
        if "\\^$.|?*+()[]{}".contains(character) {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push_str("( |$)");
    pattern
}

impl CopySystem for crate::moving::System {
    fn exists(&self, path: &Path) -> bool {
        crate::moving::MoveSystem::exists(self, path)
    }

    fn version(&self, bundle: &Path) -> Option<BundleVersion> {
        crate::moving::MoveSystem::version(self, bundle)
    }

    fn open_from(&self, bundle: &Path) -> bool {
        Self::running(&process_pattern(&bundle.join(APP_EXECUTABLE)))
    }

    fn runtime_runs_from(&self, bundle: &Path) -> bool {
        Self::running(&process_pattern(&bundle.join(RUNTIME_EXECUTABLE)))
    }

    fn open_after(&self, pid: u32, app: &Path) -> io::Result<()> {
        crate::moving::MoveSystem::open_after(self, pid, app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_matches_the_executable_and_nothing_its_characters_could_mean() {
        assert_eq!(
            process_pattern(Path::new(
                "/Users/a.b+c/Applications/Overcoil.app/Contents/MacOS/Overcoil"
            )),
            "^/Users/a\\.b\\+c/Applications/Overcoil\\.app/Contents/MacOS/Overcoil( |$)"
        );
    }
}
