//! Where this copy of the app runs from. Only the installed copy reads, registers, starts or
//! unregisters the runtime helper's background item or the app's own login item: macOS points
//! the item at the bundle of whichever copy last asked ServiceManagement about it, even for a
//! status read, so a copy run from a build folder that later goes away would leave launchd
//! nothing to start. A copy anywhere else leaves both items alone and says so in the menu
//! (decision 0035).
//!
//! A copy anywhere else but a build folder also asks, once a launch, whether to move it to the
//! Applications folder (`core::moving`). A build folder is where the repository's own builds
//! put the bundle, so the owner can open `make app-signed`'s copy beside the installed release
//! without being asked: `apps/macos/build/Overcoil.app`, which `make app` and
//! `make app-signed` build, and `dist/<folder>/Overcoil.app`, which `make release` assembles and
//! packages. They are judged by the path's last components as written, as the installed
//! locations are.
//!
//! The installed locations are where `scripts/install.sh` puts the app, and so where
//! `scripts/update.sh` and `scripts/uninstall.sh` find it: `~/Applications/Overcoil.app` by
//! default, or `/Applications/Overcoil.app`, the one other folder the install takes.

use std::path::{Path, PathBuf};

/// The installed copy's place for every user of the Mac.
pub const SHARED_INSTALLED_LOCATION: &str = "/Applications/Overcoil.app";

/// Where a copy of the app runs from, as the core and the steps judge it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Placement {
    /// One of [`installed_locations`], or a process that has no bundle of the app's to judge,
    /// such as a test's, which the platform adapter keeps from the items in any case.
    #[default]
    Installed,
    /// One of the repository's build folders, with the bundle's folder: such a copy never
    /// touches the items and never asks to be moved.
    Build { bundle: String },
    /// Anywhere else, with the bundle's folder: such a copy never touches the items, and asks
    /// once a launch whether to move it to the Applications folder.
    Elsewhere { bundle: String },
}

impl Placement {
    /// Whether this copy may touch the background item and the app's own login item.
    pub fn is_installed(&self) -> bool {
        matches!(self, Self::Installed)
    }

    /// Whether this copy asks, once a launch, to be moved to the Applications folder.
    pub fn offers_move(&self) -> bool {
        matches!(self, Self::Elsewhere { .. })
    }

    /// The bundle's folder of a copy that isn't installed.
    pub fn bundle(&self) -> Option<&str> {
        match self {
            Self::Installed => None,
            Self::Build { bundle } | Self::Elsewhere { bundle } => Some(bundle),
        }
    }
}

/// The folders a copy is installed at: `~/Applications/Overcoil.app` in the login home, when it
/// is known, and `/Applications/Overcoil.app`.
pub fn installed_locations(home: Option<&Path>) -> Vec<PathBuf> {
    home.map(|home| home.join("Applications").join("Overcoil.app"))
        .into_iter()
        .chain([PathBuf::from(SHARED_INSTALLED_LOCATION)])
        .collect()
}

/// Judges the copy whose bundle is the folder `bundle`, with the login home `home`. The paths
/// are compared as written, component by component, so a trailing slash makes no difference
/// and nothing is read from the disk.
pub fn placement(bundle: &Path, home: Option<&Path>) -> Placement {
    let text = || bundle.to_string_lossy().into_owned();
    if installed_locations(home)
        .iter()
        .any(|location| location == bundle)
    {
        Placement::Installed
    } else if in_build_folder(bundle) {
        Placement::Build { bundle: text() }
    } else {
        Placement::Elsewhere { bundle: text() }
    }
}

/// Judges the copy opened from the folder `bundle` as [`placement`] does, except that a copy App
/// Translocation runs from a random read-only folder (`translocated`) is never installed: the
/// items would point into a folder that goes away, so it counts as a copy elsewhere, which asks
/// to be moved, and moving it to where it already is takes the quarantine attribute off once
/// Gatekeeper accepts it (`crate::moving`).
pub fn judged(bundle: &Path, home: Option<&Path>, translocated: bool) -> Placement {
    match placement(bundle, home) {
        Placement::Installed if translocated => Placement::Elsewhere {
            bundle: bundle.to_string_lossy().into_owned(),
        },
        judged => judged,
    }
}

/// Whether `bundle` is an `Overcoil.app` in one of the repository's build folders:
/// `apps/macos/build/Overcoil.app` or `dist/<folder>/Overcoil.app`.
fn in_build_folder(bundle: &Path) -> bool {
    let names: Vec<&std::ffi::OsStr> = bundle
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let last = |count: usize| names.len().checked_sub(count).map(|from| &names[from..]);
    if last(1) != Some(&["Overcoil.app".as_ref()][..]) {
        return false;
    }
    let app_build = ["apps", "macos", "build", "Overcoil.app"].map(std::ffi::OsStr::new);
    last(4) == Some(&app_build[..]) || last(3).is_some_and(|tail| tail[0] == "dist")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_applications_folders_are_installed_locations() {
        let home = Path::new("/Users/someone");
        for installed in [
            "/Users/someone/Applications/Overcoil.app",
            "/Users/someone/Applications/Overcoil.app/",
            "/Applications/Overcoil.app",
        ] {
            assert_eq!(
                placement(Path::new(installed), Some(home)),
                Placement::Installed,
                "{installed}"
            );
        }
        for build in [
            "/Users/someone/src/overcoil/dist/build/Overcoil.app",
            "/Users/someone/src/overcoil/dist/Overcoil-0123456789ab/Overcoil.app",
            "/Users/someone/Code/overcoil/apps/macos/build/Overcoil.app",
            "/Users/someone/overcoil-work/feat-x/apps/macos/build/Overcoil.app/",
        ] {
            let judged = placement(Path::new(build), Some(home));
            assert!(
                matches!(judged, Placement::Build { .. }),
                "{build}: {judged:?}"
            );
            assert!(!judged.is_installed() && !judged.offers_move(), "{build}");
        }
        for elsewhere in [
            "/Users/someone/Downloads/Overcoil.app",
            "/Users/someone/Downloads/dist/Overcoil.app",
            "/Users/someone/Code/overcoil/apps/macos/Overcoil.app",
            "/Users/someone/Applications/.Overcoil.app.updating.42",
            "/Users/someone/Applications/Other/Overcoil.app",
            "/Users/other/Applications/Overcoil.app",
            "/Users/someone/Applications/Overcoil copy.app",
            "/Volumes/Overcoil/Overcoil.app",
        ] {
            assert_eq!(
                placement(Path::new(elsewhere), Some(home)),
                Placement::Elsewhere {
                    bundle: elsewhere.to_owned()
                },
                "{elsewhere}"
            );
            assert!(placement(Path::new(elsewhere), Some(home)).offers_move());
        }
        // A translocated copy is never installed, wherever it was opened from.
        assert_eq!(
            judged(Path::new("/Applications/Overcoil.app"), Some(home), true),
            Placement::Elsewhere {
                bundle: "/Applications/Overcoil.app".to_owned()
            }
        );
        assert!(judged(Path::new("/Applications/Overcoil.app"), Some(home), false).is_installed());
        assert!(
            judged(
                Path::new("/Users/someone/Downloads/Overcoil.app"),
                Some(home),
                true
            )
            .offers_move()
        );
        // Without the login home, only the shared folder is known.
        assert!(placement(Path::new("/Applications/Overcoil.app"), None).is_installed());
        assert!(
            !placement(Path::new("/Users/someone/Applications/Overcoil.app"), None).is_installed()
        );
    }
}
