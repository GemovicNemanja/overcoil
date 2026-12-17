//! A registered root and whether it can be read now.

use std::fs;
use std::io;
use std::path::PathBuf;

/// A registered root, as the chain's `root_registration` record names it (`ARCHITECTURE.md` §8.1).
/// Registration is a human decision; this crate only reads what was registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub root_id: String,
    pub name: String,
    /// The canonical directory the registration recorded.
    pub path: PathBuf,
}

/// Why a root cannot be read now, in the words of `command_unavailable`'s `reason`
/// (`spec/protocol/errors.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnavailableReason {
    /// The directory is not there, or the path no longer names a directory.
    Missing,
    /// The directory is there but cannot be read, or is on a volume that is not mounted: an
    /// unmounted or offline volume, or a permission the runtime lacks.
    Offline,
    /// The directory is in a protected location and the runtime lacks Full Disk Access, so it
    /// is not read (`spec/environment/baseline.md`, Protected locations).
    FullDiskAccess,
}

impl UnavailableReason {
    /// The registry's `reason` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Offline => "offline",
            Self::FullDiskAccess => "full_disk_access",
        }
    }
}

/// Whether a root could be read by the scan that produced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Available,
    Unavailable(UnavailableReason),
}

/// A root as one scan saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootStatus {
    pub root: Root,
    pub availability: Availability,
    /// The scan stopped at [`MAX_FILES`](crate::scan::MAX_FILES) before it had walked the
    /// whole root, so entries beyond that bound were not seen.
    pub truncated: bool,
}

/// Whether the root's directory can be opened now.
pub fn availability(root: &Root) -> Availability {
    match fs::metadata(&root.path) {
        Ok(meta) if meta.is_dir() => match fs::read_dir(&root.path) {
            Ok(_) => Availability::Available,
            Err(_) => Availability::Unavailable(UnavailableReason::Offline),
        },
        Ok(_) => Availability::Unavailable(UnavailableReason::Missing),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            Availability::Unavailable(UnavailableReason::Missing)
        }
        Err(_) => Availability::Unavailable(UnavailableReason::Offline),
    }
}
