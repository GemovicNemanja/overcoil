//! The protected locations of `spec/environment/protected-locations.json`, the folders the safety
//! setting `protected_locations.extra` adds to them, and placing a path in one without looking
//! inside any, as `spec/environment/baseline.md` (Protected locations) states.
//!
//! macOS lets the runtime helper, and everything it spawns, into the registry's locations only
//! with Full Disk Access; without it, looking inside one can raise a consent dialog that nobody
//! answers. An added folder is held to the same rule. So preparation, which reads the file system
//! for the working directory, the executable and the path inputs, is handed a [`Reach`]:
//! [`Reach::Everywhere`] when the runtime's check found the grant, and [`Reach::Unprotected`]
//! otherwise, under which nothing inside a protected location is read and [`place`] says which
//! location a path is in.
//!
//! Which locations are in force is a [`Protection`], which the runtime builds for one evaluation
//! from the value the signed chain holds and hands to every placing; nothing here reads the chain
//! or keeps a list between calls. The registry is embedded, never copied into constants. A
//! registry that doesn't parse, and added folders that can't be known, place nothing, and callers
//! treat that as a path they may not read.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

const REGISTRY_JSON: &str = include_str!("../../../spec/environment/protected-locations.json");

/// How many symbolic links [`place`] follows before it takes the rest of a path as written, the
/// limit macOS applies to a lookup (`MAXSYMLINKS`).
pub const MAX_LINKS: usize = 32;

/// What a location's folder is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Under {
    /// The login user's home folder.
    Home,
    /// The file system's root.
    Root,
}

/// One registry entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Location {
    /// The name error details and findings carry.
    pub location: String,
    pub under: Under,
    /// The folder, relative to `under`, with `/` between components.
    pub path: String,
    pub holds: String,
}

#[derive(Deserialize)]
struct Registry {
    locations: Vec<Location>,
}

/// No path can be shown to be outside every location in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    /// The embedded registry didn't parse.
    Unreadable(String),
    /// The folders added to it can't be known: the runtime couldn't read them from a verified
    /// chain, or one isn't an absolute path.
    AddedUnknown(String),
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(why) => {
                write!(f, "the protected-location registry is unreadable: {why}")
            }
            Self::AddedUnknown(why) => {
                write!(f, "the protected locations in force are unknown: {why}")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// Every entry, in the registry's order.
pub fn locations() -> Result<&'static [Location], RegistryError> {
    static REGISTRY: OnceLock<Result<Vec<Location>, RegistryError>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| {
            serde_json::from_str::<Registry>(REGISTRY_JSON)
                .map(|registry| registry.locations)
                .map_err(|error| RegistryError::Unreadable(error.to_string()))
        })
        .as_ref()
        .map(Vec::as_slice)
        .map_err(Clone::clone)
}

/// What an added folder's entry says it holds.
pub const ADDED_HOLDS: &str = "A folder the setting protected_locations.extra adds.";

/// The protected locations in force for one login user: the registry's, under the user's home
/// folder or the root, and the folders the safety setting `protected_locations.extra` adds,
/// as the runtime read its value in force from the signed chain for one evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Protection {
    home: PathBuf,
    /// Each added folder as an absolute path: as written, with `~/` taken as the home folder and
    /// `.` and `..` applied, and again with its own links resolved where that differs; or why
    /// they can't be known.
    added: Result<Vec<Location>, RegistryError>,
}

impl Protection {
    /// The registry's locations alone, for what the runtime reads beside a run.
    pub fn builtin(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            added: Ok(Vec::new()),
        }
    }

    /// The registry's locations and each of `folders`, the value of `protected_locations.extra`
    /// in force: an absolute path, or one starting `~/` for the home folder, named by the entry
    /// as written. A folder's own links are resolved as [`place`] resolves a path among the
    /// registry's locations, so nothing inside one of those is read; the folder is in force both
    /// as written and as resolved, so a path that reaches it through a link is placed in it. An
    /// entry that is neither form leaves every location unknown.
    pub fn with_added(home: &Path, folders: &[String]) -> Self {
        let builtin = Self::builtin(home);
        let mut added = Vec::new();
        for folder in folders {
            let written = match folder.strip_prefix("~/") {
                Some(rest) => normal(&home.join(rest)),
                None if folder.starts_with('/') => normal(Path::new(folder)),
                None => {
                    return Self {
                        home: home.to_path_buf(),
                        added: Err(RegistryError::AddedUnknown(format!(
                            "{folder} is not an absolute path"
                        ))),
                    };
                }
            };
            let resolved = place(&written, &builtin)
                .ok()
                .map(|placed| normal(&placed.path))
                .filter(|resolved| *resolved != written);
            for path in std::iter::once(written).chain(resolved) {
                added.push(Location {
                    location: folder.clone(),
                    under: Under::Root,
                    path: path.to_string_lossy().into_owned(),
                    holds: ADDED_HOLDS.to_owned(),
                });
            }
        }
        Self {
            home: home.to_path_buf(),
            added: Ok(added),
        }
    }

    /// Locations that can't be known, as when the chain the value is read from can't be
    /// verified: every placing fails, so nothing is read and nothing counts as outside.
    pub fn unknown(home: &Path, why: &str) -> Self {
        Self {
            home: home.to_path_buf(),
            added: Err(RegistryError::AddedUnknown(why.to_owned())),
        }
    }

    /// The login user's home folder.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Every location in force: the registry's, then the added folders'.
    fn all(&self) -> Result<Vec<&Location>, RegistryError> {
        let added = self.added.as_ref().map_err(Clone::clone)?;
        Ok(locations()?.iter().chain(added).collect())
    }
}

/// Which locations preparation may read inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The runtime holds Full Disk Access: every path is read as the login user may read it.
    Everywhere,
    /// The runtime's check did not find the grant, or the run gets none of it: nothing inside a
    /// location in force is read.
    Unprotected(Protection),
}

impl Reach {
    /// [`Reach::Unprotected`] with the registry's locations alone.
    pub fn unprotected(home: &Path) -> Self {
        Self::Unprotected(Protection::builtin(home))
    }

    /// Whether a path may be read: always under [`Reach::Everywhere`]; otherwise when [`place`]
    /// puts it in no location. Locations that can't be known allow nothing.
    pub fn may_read(&self, path: &Path) -> bool {
        match self {
            Self::Everywhere => true,
            Self::Unprotected(protection) => {
                matches!(place(path, protection), Ok(Placed { location: None, .. }))
            }
        }
    }
}

/// Where a path resolved to, and the location it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// The path with its symbolic links resolved up to the first component that is a protected
    /// location or doesn't exist, and the rest as written, with `..` taking away the component
    /// before it.
    pub path: PathBuf,
    /// The location the path is in, or none.
    pub location: Option<Location>,
}

/// Places `path` in a location `protection` holds in force, resolving its symbolic links one
/// component at a time from the root, the way the kernel looks a path up, and stopping at the
/// first component that is a location's folder, so nothing inside one is ever read. A relative
/// path is taken against the runtime's working directory.
pub fn place(path: &Path, protection: &Protection) -> Result<Placed, RegistryError> {
    let locations = protection.all()?;
    let homes = homes(&protection.home);
    let absolute = std::path::absolute(path).unwrap_or_else(|_| Path::new("/").join(path));
    let mut pending = parts(&absolute);
    let mut resolved = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = pending.pop_front() {
        if part == ".." {
            resolved.pop();
            continue;
        }
        let candidate = resolved.join(&part);
        if let Some(location) = find(&locations, &candidate, &homes) {
            return Ok(Placed {
                path: lexical(candidate, pending),
                location: Some(location),
            });
        }
        let link = match fs::symlink_metadata(&candidate) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                if links < MAX_LINKS {
                    fs::read_link(&candidate).ok()
                } else {
                    None
                }
            }
            Ok(_) => {
                resolved = candidate;
                continue;
            }
            Err(_) => None,
        };
        let Some(target) = link else {
            // A component that doesn't exist, or a link that can't be read or is one too many:
            // the rest is taken as written.
            resolved = lexical(candidate, pending);
            return Ok(Placed {
                location: find(&locations, &resolved, &homes),
                path: resolved,
            });
        };
        links += 1;
        if target.is_absolute() {
            resolved = PathBuf::from("/");
        }
        for part in parts(&target).into_iter().rev() {
            pending.push_front(part);
        }
    }
    Ok(Placed {
        location: find(&locations, &resolved, &homes),
        path: resolved,
    })
}

/// The location `path` names as written: the first location in force whose folder is `path` or
/// one of its ancestors, component by component, after lowercase mapping, since the startup
/// disk ignores case. Nothing is read.
pub fn location_of(
    path: &Path,
    protection: &Protection,
) -> Result<Option<Location>, RegistryError> {
    Ok(find(
        &protection.all()?,
        path,
        std::slice::from_ref(&protection.home),
    ))
}

/// The folder that volumes mount on.
pub const VOLUMES: &str = "/Volumes";

/// The mount point of the volume `path` names, `/Volumes/<name>`, when `path` is that folder
/// or below it, compared as [`location_of`] compares; nothing is read.
pub fn volume_of(path: &Path) -> Option<PathBuf> {
    let mut components = path.components();
    let (Some(Component::RootDir), Some(Component::Normal(volumes)), Some(Component::Normal(name))) =
        (components.next(), components.next(), components.next())
    else {
        return None;
    };
    (volumes.to_string_lossy().to_lowercase() == "volumes").then(|| Path::new(VOLUMES).join(name))
}

/// Whether a volume can be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Volume {
    /// Something is mounted at the mount point, or it leads to the startup disk, and it can be
    /// read.
    Mounted,
    /// Nothing is at the mount point, or only a folder of the disk that holds `/Volumes`.
    NotMounted,
    /// A volume is mounted there and its top folder can't be read.
    Unreadable,
}

impl Volume {
    /// The `reason` of `volume_unavailable`, or none for a mounted volume.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::Mounted => None,
            Self::NotMounted => Some("volume_not_mounted"),
            Self::Unreadable => Some("volume_unreadable"),
        }
    }
}

/// Whether the volume at `mount_point` is mounted and readable. A mount point is a folder on
/// another device than the folder that holds it, or a link to the startup disk; a plain folder
/// left under `/Volumes` is not a mounted volume. Only the mount point itself is read, and only
/// its listing once it is known to be mounted, which is inside a protected location: call this
/// with Full Disk Access.
pub fn volume_state(mount_point: &Path) -> Volume {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = fs::metadata(mount_point) else {
        return Volume::NotMounted;
    };
    let is_startup_disk = fs::canonicalize(mount_point).is_ok_and(|real| real == Path::new("/"));
    let parent_device = mount_point
        .parent()
        .and_then(|parent| fs::metadata(parent).ok())
        .map(|parent| parent.dev());
    if !meta.is_dir() || (!is_startup_disk && parent_device == Some(meta.dev())) {
        return Volume::NotMounted;
    }
    if fs::read_dir(mount_point).is_err() {
        return Volume::Unreadable;
    }
    Volume::Mounted
}

/// The home folder as given and, when it differs, with its own links resolved. The home folder
/// is not a protected location, so resolving it reads nothing inside one.
fn homes(home: &Path) -> Vec<PathBuf> {
    let mut homes = vec![home.to_path_buf()];
    if let Ok(canonical) = fs::canonicalize(home)
        && canonical != home
    {
        homes.push(canonical);
    }
    homes
}

fn find(locations: &[&Location], path: &Path, homes: &[PathBuf]) -> Option<Location> {
    let path = folded(path);
    let found = locations.iter().find(|location| {
        let tail: Vec<String> = location
            .path
            .split('/')
            .filter(|part| !part.is_empty())
            .map(str::to_lowercase)
            .collect();
        let bases: Vec<Vec<String>> = match location.under {
            Under::Root => vec![Vec::new()],
            Under::Home => homes.iter().map(|home| folded(home)).collect(),
        };
        bases.into_iter().any(|mut prefix| {
            prefix.extend(tail.iter().cloned());
            path.len() >= prefix.len() && path.iter().zip(&prefix).all(|(a, b)| a == b)
        })
    });
    found.map(|location| (*location).clone())
}

/// `path` with `.` dropped and each `..` taking away the component before it, read from no file;
/// relative when `path` is.
fn normal(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => normal.push("/"),
            Component::ParentDir => {
                normal.pop();
            }
            Component::Normal(part) => normal.push(part),
            Component::CurDir | Component::Prefix(_) => {}
        }
    }
    normal
}

/// The normal components of an absolute path, lowercased.
fn folded(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect()
}

/// The components still to resolve: names, and `..` as itself. The root and `.` add nothing.
fn parts(path: &Path) -> VecDeque<OsString> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_os_string()),
            Component::ParentDir => Some(OsString::from("..")),
            _ => None,
        })
        .collect()
}

/// `base` with the rest of a path appended as written, `..` taking away the component before it.
fn lexical(mut base: PathBuf, rest: VecDeque<OsString>) -> PathBuf {
    for part in rest {
        if part == ".." {
            base.pop();
        } else {
            base.push(part);
        }
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_registry_parses() {
        let names: Vec<&str> = locations()
            .unwrap()
            .iter()
            .map(|location| location.location.as_str())
            .collect();
        assert!(names.contains(&"documents"));
        assert!(names.contains(&"volumes"));
    }

    #[test]
    fn a_location_is_its_folder_and_everything_below_it_whatever_the_case() {
        let home = Path::new("/Users/someone");
        let at = |path: &str| {
            location_of(Path::new(path), &Protection::builtin(home))
                .unwrap()
                .map(|location| location.location)
        };
        assert_eq!(at("/Users/someone/Documents").as_deref(), Some("documents"));
        assert_eq!(
            at("/Users/someone/documents/reports/q3").as_deref(),
            Some("documents")
        );
        assert_eq!(
            at("/Users/someone/Library/Mobile Documents/x").as_deref(),
            Some("icloud_drive")
        );
        assert_eq!(
            at("/Users/someone/Library/Containers/com.apple.mail/Data/Library").as_deref(),
            Some("app_containers")
        );
        assert_eq!(
            at("/Users/someone/library/containers").as_deref(),
            Some("app_containers")
        );
        assert_eq!(
            at("/Users/someone/Library/Group Containers/group.com.example.notes/db").as_deref(),
            Some("app_group_containers")
        );
        assert_eq!(
            at("/Users/someone/library/group containers").as_deref(),
            Some("app_group_containers")
        );
        assert_eq!(at("/Users/someone/Library/Containers2").as_deref(), None);
        assert_eq!(at("/Users/someone/Library/Group").as_deref(), None);
        assert_eq!(at("/Volumes/Backup/reports").as_deref(), Some("volumes"));
        assert_eq!(at("/volumes").as_deref(), Some("volumes"));
        // A sibling that only begins with a location's name, the home folder itself, and another
        // user's Documents are not in a location.
        assert_eq!(at("/Users/someone/Documents2").as_deref(), None);
        assert_eq!(at("/Users/someone").as_deref(), None);
        assert_eq!(at("/Users/other/Documents").as_deref(), None);
        assert_eq!(at("/Users/someone/Library").as_deref(), None);
    }

    /// A disposable home folder whose Documents folder nobody may look inside, so a test that
    /// passes shows nothing read inside it.
    fn sealed_home(name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let home = std::env::temp_dir().join(format!(
            "overcoil-engine-locations-{name}-{}",
            std::process::id()
        ));
        let _ = fs::set_permissions(home.join("Documents"), fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join("Documents/reports")).unwrap();
        fs::create_dir_all(home.join("work")).unwrap();
        let home = fs::canonicalize(home).unwrap();
        fs::set_permissions(home.join("Documents"), fs::Permissions::from_mode(0o000)).unwrap();
        home
    }

    fn unseal(home: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(home.join("Documents"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(home).unwrap();
    }

    fn placed(path: &Path, home: &Path) -> (PathBuf, Option<String>) {
        placed_in(path, &Protection::builtin(home))
    }

    fn placed_in(path: &Path, protection: &Protection) -> (PathBuf, Option<String>) {
        let placed = place(path, protection).unwrap();
        (
            placed.path,
            placed.location.map(|location| location.location),
        )
    }

    #[test]
    fn placing_follows_links_up_to_a_location_and_never_looks_inside() {
        let home = sealed_home("links");
        std::os::unix::fs::symlink(home.join("Documents/reports"), home.join("reports")).unwrap();
        std::os::unix::fs::symlink("Documents", home.join("docs")).unwrap();
        std::os::unix::fs::symlink("/Volumes/OvercoilTestNoSuchVolume/x", home.join("drive"))
            .unwrap();
        std::os::unix::fs::symlink("work", home.join("elsewhere")).unwrap();

        // A link that leads into a location is caught, and what follows it is taken as written.
        assert_eq!(
            placed(&home.join("reports/q3/../q4"), &home),
            (
                home.join("Documents/reports/q4"),
                Some("documents".to_owned())
            )
        );
        assert_eq!(
            placed(&home.join("docs"), &home),
            (home.join("Documents"), Some("documents".to_owned()))
        );
        assert_eq!(
            placed(&home.join("drive/reports"), &home),
            (
                PathBuf::from("/Volumes/OvercoilTestNoSuchVolume/x/reports"),
                Some("volumes".to_owned())
            )
        );
        // `..` after a component that doesn't exist, and the case the startup disk ignores.
        assert_eq!(
            placed(&home.join("missing/../DOCUMENTS/x"), &home).1,
            Some("documents".to_owned())
        );
        // A link that stays outside resolves in full, and a path outside is in no location.
        assert_eq!(
            placed(&home.join("elsewhere/sub"), &home),
            (home.join("work/sub"), None)
        );
        assert!(Reach::unprotected(&home).may_read(&home.join("work")));
        assert!(!Reach::unprotected(&home).may_read(&home.join("reports")));
        assert!(Reach::Everywhere.may_read(&home.join("reports")));
        unseal(&home);
    }

    #[test]
    fn a_link_loop_is_taken_as_written_after_the_limit() {
        let home = sealed_home("loop");
        std::os::unix::fs::symlink(home.join("b"), home.join("a")).unwrap();
        std::os::unix::fs::symlink(home.join("a"), home.join("b")).unwrap();
        let (_, location) = placed(&home.join("a/Documents"), &home);
        assert_eq!(location, None);
        unseal(&home);
    }

    #[test]
    fn no_added_folder_places_as_the_registry_alone() {
        let home = sealed_home("none-added");
        std::os::unix::fs::symlink(home.join("Documents/reports"), home.join("reports")).unwrap();
        let none = Protection::with_added(&home, &[]);
        assert_eq!(none, Protection::builtin(&home));
        for path in [
            "reports/q3",
            "Documents",
            "documents/x",
            "work/sub",
            "Documents2",
            "missing/../Downloads/x",
        ] {
            assert_eq!(
                placed_in(&home.join(path), &none),
                placed(&home.join(path), &home),
                "{path}"
            );
        }
        unseal(&home);
    }

    /// A home folder whose `clients` folder, added by the test, nobody may look inside either.
    fn sealed_clients(home: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let clients = home.join("work/clients");
        fs::create_dir_all(clients.join("acme")).unwrap();
        fs::set_permissions(&clients, fs::Permissions::from_mode(0o000)).unwrap();
        clients
    }

    fn unseal_clients(clients: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(clients, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn an_added_folder_is_placed_like_a_registry_location_and_never_looked_inside() {
        let home = sealed_home("added");
        let clients = sealed_clients(&home);
        std::os::unix::fs::symlink(clients.join("acme"), home.join("acme")).unwrap();
        let added = Protection::with_added(&home, &["~/work/clients".to_owned()]);
        let name = Some("~/work/clients".to_owned());

        // The folder, below it whatever the case, and through a link that leads into it, which
        // is followed up to the folder and no further.
        assert_eq!(placed_in(&clients, &added), (clients.clone(), name.clone()));
        assert_eq!(
            placed_in(&home.join("Work/CLIENTS/acme/notes.md"), &added).1,
            name
        );
        assert_eq!(
            placed_in(&home.join("acme/../acme/q3"), &added),
            (clients.join("acme/q3"), name.clone())
        );
        // A sibling that only begins with its name, and its parent, are in nothing; a registry
        // location still names itself.
        assert_eq!(placed_in(&home.join("work/clients2"), &added).1, None);
        assert_eq!(placed_in(&home.join("work"), &added).1, None);
        assert_eq!(
            placed_in(&home.join("Documents/x"), &added).1,
            Some("documents".to_owned())
        );
        assert_eq!(
            location_of(&home.join("work/clients/acme"), &added)
                .unwrap()
                .map(|location| location.location),
            name
        );
        let reach = Reach::Unprotected(added);
        assert!(!reach.may_read(&home.join("acme")));
        assert!(reach.may_read(&home.join("work")));
        assert!(Reach::unprotected(&home).may_read(&home.join("acme")));
        unseal_clients(&clients);
        unseal(&home);
    }

    #[test]
    fn an_added_folder_is_normalised_and_in_force_as_written_and_as_its_links_resolve() {
        let home = sealed_home("added-links");
        let clients = sealed_clients(&home);
        // `~/projects` leads to `~/work`, and `~/alias` is a link to the folder itself.
        std::os::unix::fs::symlink(home.join("work"), home.join("projects")).unwrap();
        std::os::unix::fs::symlink(&clients, home.join("alias")).unwrap();

        let through = Protection::with_added(&home, &["~/projects/./x/../clients/".to_owned()]);
        assert_eq!(
            placed_in(&home.join("work/clients/acme"), &through).1,
            Some("~/projects/./x/../clients/".to_owned()),
            "the folder its link leads to"
        );
        assert_eq!(
            placed_in(&home.join("projects/clients"), &through).1,
            Some("~/projects/./x/../clients/".to_owned()),
            "the folder as written"
        );

        let alias = Protection::with_added(&home, &["~/alias".to_owned()]);
        assert_eq!(
            placed_in(&home.join("alias/acme"), &alias).0,
            home.join("alias/acme")
        );
        assert_eq!(
            placed_in(&home.join("work/clients/acme"), &alias).1,
            Some("~/alias".to_owned())
        );

        // An absolute entry is taken as written, and the home folder's own spelling is not `~`.
        let absolute = Protection::with_added(&home, &[clients.to_string_lossy().into_owned()]);
        assert!(placed_in(&home.join("alias/acme"), &absolute).1.is_some());
        unseal_clients(&clients);
        unseal(&home);
    }

    #[test]
    fn added_folders_that_cant_be_known_place_nothing() {
        let home = Path::new("/Users/someone");
        for unknown in [
            Protection::with_added(home, &["work/clients".to_owned()]),
            Protection::with_added(home, &["~".to_owned()]),
            Protection::unknown(home, "the signed chain can\u{2019}t be verified"),
        ] {
            assert!(matches!(
                place(&home.join("work"), &unknown),
                Err(RegistryError::AddedUnknown(_))
            ));
            assert!(location_of(&home.join("work"), &unknown).is_err());
            assert!(!Reach::Unprotected(unknown).may_read(Path::new("/tmp")));
        }
    }

    #[test]
    fn a_volume_is_named_by_its_mount_point_and_a_plain_folder_is_not_mounted() {
        assert_eq!(
            volume_of(Path::new("/Volumes/Backup/reports/q3")),
            Some(PathBuf::from("/Volumes/Backup"))
        );
        assert_eq!(
            volume_of(Path::new("/volumes/Backup")),
            Some(PathBuf::from("/Volumes/Backup"))
        );
        assert_eq!(volume_of(Path::new("/Volumes")), None);
        assert_eq!(volume_of(Path::new("/Users/someone/Volumes/x")), None);

        let home = sealed_home("volumes");
        // A folder on the same disk as the folder that holds it is no mount, and neither is a
        // name nothing is at.
        assert_eq!(volume_state(&home.join("work")), Volume::NotMounted);
        assert_eq!(volume_state(&home.join("absent")), Volume::NotMounted);
        // A link to the startup disk is the startup disk.
        std::os::unix::fs::symlink("/", home.join("startup")).unwrap();
        assert_eq!(volume_state(&home.join("startup")), Volume::Mounted);
        assert_eq!(Volume::NotMounted.reason(), Some("volume_not_mounted"));
        assert_eq!(Volume::Mounted.reason(), None);
        unseal(&home);
    }
}
