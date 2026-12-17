//! Managed writes (`ARCHITECTURE.md` §8.2): the `write` transaction of `spec/storage/transactions.md`,
//! from the file system's side.
//!
//! A write names what it expects at its target: absence for a creation, or the full-file
//! revision it was based on. The caller has already validated the new bytes. [`write`] then
//!
//! 1. walks the target's directories from the registered root, comparing file identities and
//!    refusing a symbolic link anywhere on the way, and reads the target without following a
//!    link, so the path stays inside its root by file identity and not only by name;
//! 2. keeps the revision it replaces, with its bytes, in one store commit;
//! 3. writes the new bytes to a temporary file beside the target and flushes it to stable
//!    storage, confirms the target still holds what was expected and that every directory on
//!    the way is still the one it walked, replaces the target in one rename (a creation links
//!    the temporary file into place, which fails when anything appeared there), confirms the
//!    file now at the path is the one it wrote, and flushes the directory;
//! 4. records the new revision with origin `managed`, or `adoption` for an adopted file, and its
//!    principal, the catalogue row and the deduplication row with the result, in one store
//!    commit.
//!
//! [`place`] is steps 1 to 3 alone, which a restore reuses to put an archived file back where
//! nothing is; [`remove`] takes an archived file away the same way, by file identity and only
//! while it holds the archived revision (`spec/storage/transactions.md`, archive and restore).
//!
//! A write killed between its temporary file and the rename leaves that file behind.
//! [`remove_leftovers`] removes such files at startup, matched by their exact name pattern.
//! The caller serializes writes, so no two run at once. A write is a proposal: nothing here
//! reads or writes the chain, so no write approves, admits or changes the admission of
//! anything. The crash points of `spec/storage/crash-points.json` for this transaction are
//! [`Point`]; [`write`] asks its `crash` argument at each one whether the process dies there,
//! and the runtime's own caller always answers no.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write as _};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use overcoil_catalogue::{Availability, FileIdentity, Root, ScanOptions, UnavailableReason};
use overcoil_engine::locations::Reach;
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::open::Store;
use overcoil_store::writes::WriteRecord;

use crate::platform;

/// The crash points of the `write` transaction, in `spec/storage/crash-points.json`'s words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    /// The prior revision's bytes were committed; the file is untouched.
    AfterPriorSaved,
    /// The file was replaced; the new revision is not yet recorded.
    AfterRename,
    /// The commit returned.
    AfterCommit,
}

impl Point {
    pub const ALL: [Self; 3] = [Self::AfterPriorSaved, Self::AfterRename, Self::AfterCommit];

    /// The registry's name for the point.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AfterPriorSaved => "write.after_prior_saved",
            Self::AfterRename => "write.after_rename",
            Self::AfterCommit => "write.after_commit",
        }
    }
}

/// What a write expects at its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expect {
    /// Nothing is there: a creation.
    Absent,
    /// A regular file with this full-file revision.
    Revision(String),
}

/// A path inside a registered root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub root: Root,
    /// `/`-separated, relative, with no `.`, `..` or empty segment; the caller checks that.
    pub path: String,
    /// Where the runtime may read, from its Full Disk Access check for this write: a root it
    /// withholds is refused as unavailable before anything under it is read.
    pub reach: Reach,
}

impl Target {
    fn file(&self) -> PathBuf {
        self.path
            .split('/')
            .fold(self.root.path.clone(), |path, component| {
                path.join(component)
            })
    }
}

/// Why a write did not happen, or stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The root cannot be read now: it is gone, or its volume is not there.
    RootUnavailable(UnavailableReason),
    /// The path leaves its root: a symbolic link on the way or at the target, or a directory
    /// that is no longer the one the write walked.
    OutsideRoot,
    /// A creation found something at its target: a regular file has its revision.
    Exists { revision: Option<String> },
    /// The target does not hold the expected revision: its current one, or none when no
    /// regular file is there.
    Conflict { current: Option<String> },
    /// A directory on the way is something else.
    NotADirectory,
    /// The file system refused an operation.
    Io(String),
    /// The store refused a commit.
    Store(String),
    /// The process died at this point, as the caller's `crash` asked. Nothing after it ran.
    Crashed(Point),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RootUnavailable(reason) => write!(f, "the root is {}", reason.as_str()),
            Self::OutsideRoot => f.write_str("the path leaves its root"),
            Self::Exists { .. } => f.write_str("something is already at the path"),
            Self::Conflict { .. } => f.write_str("the file is not at the expected revision"),
            Self::NotADirectory => f.write_str("a directory on the path is not a directory"),
            Self::Io(detail) => write!(f, "file system: {detail}"),
            Self::Store(detail) => write!(f, "store: {detail}"),
            Self::Crashed(point) => write!(f, "stopped at {}", point.as_str()),
        }
    }
}

/// A directory's identity on its volume.
type DirIdentity = (u64, u64);

fn dir_identity(meta: &fs::Metadata) -> DirIdentity {
    (meta.dev(), meta.ino())
}

/// What is at the target now.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    Absent,
    /// A regular file, with its bytes and permission bits.
    File {
        bytes: Vec<u8>,
        mode: u32,
    },
    /// Something that is not a regular file.
    Other,
}

fn io(error: &io::Error) -> Refusal {
    Refusal::Io(error.to_string())
}

/// The root, checked the way the catalogue checks it, then required to be the directory itself
/// and not a link to one.
fn root_identity(root: &Root, reach: &Reach) -> Result<DirIdentity, Refusal> {
    if let Availability::Unavailable(reason) = crate::catalogue::root_availability(root, reach) {
        return Err(Refusal::RootUnavailable(reason));
    }
    match fs::symlink_metadata(&root.path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(Refusal::OutsideRoot),
        Ok(meta) if meta.is_dir() => Ok(dir_identity(&meta)),
        Ok(_) => Err(Refusal::RootUnavailable(UnavailableReason::Missing)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(Refusal::RootUnavailable(UnavailableReason::Missing))
        }
        Err(_) => Err(Refusal::RootUnavailable(UnavailableReason::Offline)),
    }
}

/// Walks the target's directories from the root, recording each one's identity. A directory
/// that does not exist is created when `create` is set; otherwise the walk ends with `None`,
/// since nothing can be at the target.
fn walk(target: &Target, create: bool) -> Result<Option<Vec<(PathBuf, DirIdentity)>>, Refusal> {
    let mut chain = vec![(
        target.root.path.clone(),
        root_identity(&target.root, &target.reach)?,
    )];
    let components: Vec<&str> = target.path.split('/').collect();
    let Some((_, directories)) = components.split_last() else {
        return Err(Refusal::NotADirectory);
    };
    let mut dir = target.root.path.clone();
    for component in directories {
        let parent = dir.clone();
        dir.push(component);
        let meta = match fs::symlink_metadata(&dir) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound && create => {
                match fs::create_dir(&dir) {
                    Ok(()) => sync_dir(&parent)?,
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(io(&error)),
                }
                fs::symlink_metadata(&dir).map_err(|error| io(&error))?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io(&error)),
        };
        if meta.file_type().is_symlink() {
            return Err(Refusal::OutsideRoot);
        }
        if !meta.is_dir() {
            return Err(Refusal::NotADirectory);
        }
        chain.push((dir.clone(), dir_identity(&meta)));
    }
    Ok(Some(chain))
}

/// Confirms every directory on the way is still the one the walk recorded. A root that is gone
/// is unavailable; anything else that changed is an escape.
fn reverify(chain: &[(PathBuf, DirIdentity)]) -> Result<(), Refusal> {
    for (index, (dir, identity)) in chain.iter().enumerate() {
        match fs::symlink_metadata(dir) {
            Ok(meta)
                if !meta.file_type().is_symlink()
                    && meta.is_dir()
                    && dir_identity(&meta) == *identity => {}
            Err(error) if index == 0 && error.kind() == io::ErrorKind::NotFound => {
                return Err(Refusal::RootUnavailable(UnavailableReason::Missing));
            }
            _ => return Err(Refusal::OutsideRoot),
        }
    }
    Ok(())
}

/// Reads what is at the target, never through a symbolic link.
fn read_target(file: &Path) -> Result<Found, Refusal> {
    let meta = match fs::symlink_metadata(file) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Absent),
        Err(error) => return Err(io(&error)),
    };
    if meta.file_type().is_symlink() {
        return Err(Refusal::OutsideRoot);
    }
    if !meta.is_file() {
        return Ok(Found::Other);
    }
    let mut handle = match platform::open_no_follow(file) {
        Ok(handle) => handle,
        Err(error) if platform::is_symlink_refusal(&error) => return Err(Refusal::OutsideRoot),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Absent),
        Err(error) => return Err(io(&error)),
    };
    let mut bytes = Vec::new();
    handle.read_to_end(&mut bytes).map_err(|error| io(&error))?;
    Ok(Found::File {
        bytes,
        mode: meta.permissions().mode() & 0o7777,
    })
}

/// Holds the target to the expectation, returning the file it replaces.
fn expected(expect: &Expect, found: Found) -> Result<Option<(Vec<u8>, u32)>, Refusal> {
    match (expect, found) {
        (Expect::Absent, Found::Absent) => Ok(None),
        (Expect::Absent, Found::File { bytes, .. }) => Err(Refusal::Exists {
            revision: Some(overcoil_format::full_file_revision(&bytes)),
        }),
        (Expect::Absent, Found::Other) => Err(Refusal::Exists { revision: None }),
        (Expect::Revision(revision), Found::File { bytes, mode }) => {
            let current = overcoil_format::full_file_revision(&bytes);
            if current == *revision {
                Ok(Some((bytes, mode)))
            } else {
                Err(Refusal::Conflict {
                    current: Some(current),
                })
            }
        }
        (Expect::Revision(_), Found::Absent | Found::Other) => {
            Err(Refusal::Conflict { current: None })
        }
    }
}

/// Checks the target against the expectation without changing anything, and returns the bytes
/// of the file a write would replace: containment, then the expected revision or absence.
pub fn inspect(target: &Target, expect: &Expect) -> Result<Option<Vec<u8>>, Refusal> {
    let Some(_) = walk(target, false)? else {
        return expected(expect, Found::Absent).map(|_| None);
    };
    Ok(expected(expect, read_target(&target.file())?)?.map(|(bytes, _)| bytes))
}

fn sync_dir(dir: &Path) -> Result<(), Refusal> {
    File::open(dir)
        .and_then(|handle| handle.sync_all())
        .map_err(|error| io(&error))
}

/// What every temporary write file's name ends in.
const TEMPORARY_SUFFIX: &str = ".overcoil-write";

/// How many random bytes a temporary write file's name carries, as two lowercase hexadecimal
/// digits each.
const TEMPORARY_RANDOM_BYTES: usize = 8;

/// A name beside the target that no scan reads, since it does not end in `.md`:
/// `.<name>.<random>.overcoil-write`.
fn temporary_name(file_name: &str) -> Result<String, Refusal> {
    let mut random = [0u8; TEMPORARY_RANDOM_BYTES];
    platform::random_bytes(&mut random).map_err(|error| io(&error))?;
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(".{file_name}.{suffix}{TEMPORARY_SUFFIX}"))
}

/// Whether a file name is one [`temporary_name`] makes: a dot, a command file's name, a dot,
/// sixteen lowercase hexadecimal digits, and `.overcoil-write`. Nothing else matches.
pub fn is_leftover_name(name: &str) -> bool {
    let Some(inner) = name
        .strip_prefix('.')
        .and_then(|rest| rest.strip_suffix(TEMPORARY_SUFFIX))
    else {
        return false;
    };
    let Some((target, random)) = inner.rsplit_once('.') else {
        return false;
    };
    random.len() == TEMPORARY_RANDOM_BYTES * 2
        && random
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && overcoil_format::examples_folder(target).is_some()
}

/// Removes the temporary files killed writes left behind, at startup, before the scan: every
/// regular file whose name [`is_leftover_name`] accepts, in the directories of each available
/// root that the catalogue's walk reads, which are the only ones a write can target. A symbolic
/// link, a directory or any other name is left alone, and so is a root that is itself a link.
/// Returns the files removed; one that cannot be removed is reported on standard error and
/// stays, since no scan reads it.
pub fn remove_leftovers(roots: &[Root], reach: &Reach) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for root in roots {
        if crate::catalogue::root_availability(root, reach) != Availability::Available {
            continue;
        }
        let root_is_directory = fs::symlink_metadata(&root.path)
            .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink());
        if !root_is_directory {
            continue;
        }
        for dir in overcoil_catalogue::directories(&root.path, &ScanOptions::new()) {
            // A directory replaced by a link since the walk is not followed.
            let still_directory = fs::symlink_metadata(&dir)
                .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink());
            if !still_directory {
                continue;
            }
            let Ok(children) = fs::read_dir(&dir) else {
                continue;
            };
            for child in children.flatten() {
                let is_leftover = child.file_name().to_str().is_some_and(is_leftover_name);
                let is_file = fs::symlink_metadata(child.path())
                    .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink());
                if !(is_leftover && is_file) {
                    continue;
                }
                let path = child.path();
                match fs::remove_file(&path) {
                    Ok(()) => removed.push(path),
                    Err(error) => eprintln!(
                        "overcoil-runtime: a leftover write file stays at {}: {error}",
                        path.display()
                    ),
                }
            }
        }
    }
    removed
}

/// Writes the bytes to a new file and flushes them to stable storage.
fn write_temporary(path: &Path, bytes: &[u8], mode: Option<u32>) -> Result<FileIdentity, Refusal> {
    let mut handle = File::options()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| io(&error))?;
    let written = (|| {
        handle.write_all(bytes)?;
        if let Some(mode) = mode {
            handle.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        handle.sync_all()?;
        handle.metadata()
    })();
    match written {
        Ok(meta) => Ok(FileIdentity {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
        }),
        Err(error) => {
            let _ = fs::remove_file(path);
            Err(io(&error))
        }
    }
}

/// What one write does.
#[derive(Debug, Clone)]
pub struct Plan {
    pub target: Target,
    pub expect: Expect,
    pub bytes: Vec<u8>,
    /// What step 4 commits. The written revision's bytes are `bytes`, and the row's file
    /// identity is filled in from the file the write put in place.
    pub record: WriteRecord,
    pub now_ms: i64,
}

/// Performs a managed write. The caller has validated `plan.bytes` and serializes writes.
/// `crash` is asked at each [`Point`]; when it answers true the write stops there, as a
/// process that died would, and returns [`Refusal::Crashed`].
pub fn write(
    store: &Mutex<Store>,
    plan: &Plan,
    crash: &mut dyn FnMut(Point) -> bool,
) -> Result<FileIdentity, Refusal> {
    let written = place(
        store,
        &plan.target,
        &plan.expect,
        &plan.bytes,
        &plan.record.revision.command_id,
        plan.now_ms,
        crash,
    )?;

    // Step 4: the new revision, the catalogue row and the submission, in one commit.
    let mut record = plan.record.clone();
    let column = |value: u64| i64::try_from(value).ok();
    record.row.file_device = column(written.device);
    record.row.file_inode = column(written.inode);
    record.row.file_size = column(written.size);
    store
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .record_write(&record)
        .map_err(|error| Refusal::Store(error.to_string()))?;
    if crash(Point::AfterCommit) {
        return Err(Refusal::Crashed(Point::AfterCommit));
    }
    Ok(written)
}

/// Steps 1 to 3 of a managed write: containment and the expectation, the replaced revision kept
/// under `command_id`, and the new bytes put in place, with `crash` asked at the first two of
/// [`Point`]. What the new file is recorded as is the caller's: [`write`] records a written
/// revision, and a restore marks its tombstone restored (`spec/storage/transactions.md`).
pub fn place(
    store: &Mutex<Store>,
    target: &Target,
    expect: &Expect,
    bytes: &[u8],
    command_id: &str,
    now_ms: i64,
    crash: &mut dyn FnMut(Point) -> bool,
) -> Result<FileIdentity, Refusal> {
    let create = *expect == Expect::Absent;
    let file = target.file();
    // Step 1: containment by file identity, then the expectation.
    let Some(chain) = walk(target, create)? else {
        expected(expect, Found::Absent)?;
        return Err(Refusal::Conflict { current: None });
    };
    let prior = expected(expect, read_target(&file)?)?;

    // Step 2: the revision being replaced is durable before the file changes.
    if let Some((prior_bytes, _)) = &prior {
        let revision = NewRevision {
            command_id: command_id.to_owned(),
            full_file_revision: overcoil_format::full_file_revision(prior_bytes),
            origin: RevisionOrigin::External,
            written_by: None,
            first_observed_at: now_ms,
            source: prior_bytes.clone(),
        };
        store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keep_prior_revision(&revision)
            .map_err(|error| Refusal::Store(error.to_string()))?;
    }
    if crash(Point::AfterPriorSaved) {
        return Err(Refusal::Crashed(Point::AfterPriorSaved));
    }

    // Step 3: the new bytes beside the target, then one atomic replacement.
    let Some((parent, _)) = chain.last() else {
        return Err(Refusal::NotADirectory);
    };
    let file_name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or(Refusal::NotADirectory)?;
    let temporary = parent.join(temporary_name(&file_name)?);
    let written = write_temporary(&temporary, bytes, prior.as_ref().map(|(_, mode)| *mode))?;
    let replaced = (|| {
        expected(expect, read_target(&file)?)?;
        reverify(&chain)?;
        if create {
            match fs::hard_link(&temporary, &file) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(expected(expect, read_target(&file)?)
                        .err()
                        .unwrap_or(Refusal::Exists { revision: None }));
                }
                // A volume without hard links gets the rename, after the absence check above.
                Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                    return fs::rename(&temporary, &file).map_err(|error| io(&error));
                }
                Err(error) => return Err(io(&error)),
            }
            fs::remove_file(&temporary).map_err(|error| io(&error))
        } else {
            fs::rename(&temporary, &file).map_err(|error| io(&error))
        }
    })();
    if let Err(refusal) = replaced {
        let _ = fs::remove_file(&temporary);
        return Err(refusal);
    }
    let landed = fs::symlink_metadata(&file).map_err(|error| io(&error))?;
    if landed.file_type().is_symlink()
        || landed.dev() != written.device
        || landed.ino() != written.inode
    {
        return Err(Refusal::OutsideRoot);
    }
    sync_dir(parent)?;
    if crash(Point::AfterRename) {
        return Err(Refusal::Crashed(Point::AfterRename));
    }
    Ok(written)
}

/// What [`remove`] did with the file an archive names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    /// The file held the archived revision and is gone.
    Removed,
    /// Something else is at the path now, or nothing is: it is left as it is.
    Left,
}

/// Removes an archived file (`spec/storage/transactions.md`, archive, step 3): the target is
/// reached as a write reaches it, by file identity and never through a link, and removed only
/// while it still holds `revision`; the directory is flushed afterwards. A file saved over it
/// since the archive was committed is left.
pub fn remove(target: &Target, revision: &str) -> Result<Removal, Refusal> {
    let Some(chain) = walk(target, false)? else {
        return Ok(Removal::Left);
    };
    let file = target.file();
    let Found::File { bytes, .. } = read_target(&file)? else {
        return Ok(Removal::Left);
    };
    if overcoil_format::full_file_revision(&bytes) != revision {
        return Ok(Removal::Left);
    }
    reverify(&chain)?;
    match fs::remove_file(&file) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Removal::Left),
        Err(error) => return Err(io(&error)),
    }
    let Some((parent, _)) = chain.last() else {
        return Err(Refusal::NotADirectory);
    };
    sync_dir(parent)?;
    Ok(Removal::Removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str) -> (Dir, Root) {
        let base = std::env::temp_dir().join(format!("oc-w-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("root")).unwrap();
        let root = Root {
            root_id: "root_00000000000000000000000000".to_owned(),
            name: "r".to_owned(),
            path: fs::canonicalize(base.join("root")).unwrap(),
        };
        (Dir(base), root)
    }

    fn target(root: &Root, path: &str) -> Target {
        Target {
            root: root.clone(),
            path: path.to_owned(),
            reach: Reach::Everywhere,
        }
    }

    #[test]
    fn the_points_are_the_registry_names() {
        let names: Vec<&str> = Point::ALL.iter().map(|p| p.as_str()).collect();
        assert_eq!(
            names,
            [
                "write.after_prior_saved",
                "write.after_rename",
                "write.after_commit"
            ]
        );
    }

    #[test]
    fn inspect_holds_the_target_to_the_expectation() {
        let (_dir, root) = dir("inspect");
        fs::write(root.path.join("a.md"), b"one").unwrap();
        let revision = overcoil_format::full_file_revision(b"one");
        assert_eq!(
            inspect(&target(&root, "a.md"), &Expect::Revision(revision.clone())),
            Ok(Some(b"one".to_vec()))
        );
        assert_eq!(
            inspect(&target(&root, "a.md"), &Expect::Absent),
            Err(Refusal::Exists {
                revision: Some(revision.clone())
            })
        );
        assert_eq!(
            inspect(
                &target(&root, "a.md"),
                &Expect::Revision("stale".to_owned())
            ),
            Err(Refusal::Conflict {
                current: Some(revision.clone())
            })
        );
        assert_eq!(
            inspect(&target(&root, "no/such/b.md"), &Expect::Absent),
            Ok(None)
        );
        assert_eq!(
            inspect(&target(&root, "no/such/b.md"), &Expect::Revision(revision)),
            Err(Refusal::Conflict { current: None })
        );
        fs::create_dir(root.path.join("d.md")).unwrap();
        assert_eq!(
            inspect(&target(&root, "d.md"), &Expect::Absent),
            Err(Refusal::Exists { revision: None })
        );
        fs::write(root.path.join("file"), b"x").unwrap();
        assert_eq!(
            inspect(&target(&root, "file/c.md"), &Expect::Absent),
            Err(Refusal::NotADirectory)
        );
    }

    #[test]
    fn links_on_the_way_or_at_the_target_are_escapes() {
        let (dir, root) = dir("links");
        let outside = dir.0.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("a.md"), b"outside").unwrap();
        symlink(&outside, root.path.join("linked")).unwrap();
        symlink(outside.join("a.md"), root.path.join("a.md")).unwrap();
        assert_eq!(
            inspect(&target(&root, "linked/new.md"), &Expect::Absent),
            Err(Refusal::OutsideRoot)
        );
        assert_eq!(
            inspect(&target(&root, "a.md"), &Expect::Absent),
            Err(Refusal::OutsideRoot)
        );
        // The root itself replaced by a link to another directory.
        let moved = dir.0.join("moved");
        fs::rename(&root.path, &moved).unwrap();
        symlink(&outside, &root.path).unwrap();
        assert_eq!(
            inspect(&target(&root, "b.md"), &Expect::Absent),
            Err(Refusal::OutsideRoot)
        );
        fs::remove_file(&root.path).unwrap();
        assert_eq!(
            inspect(&target(&root, "b.md"), &Expect::Absent),
            Err(Refusal::RootUnavailable(UnavailableReason::Missing))
        );
        assert_eq!(fs::read(outside.join("a.md")).unwrap(), b"outside");
    }

    #[test]
    fn a_directory_replaced_after_the_walk_is_an_escape_and_a_vanished_root_is_unavailable() {
        let (dir, root) = dir("reverify");
        fs::create_dir(root.path.join("sub")).unwrap();
        let chain = walk(&target(&root, "sub/a.md"), false).unwrap().unwrap();
        assert_eq!(reverify(&chain), Ok(()));
        // Swapped for another directory at the same path: same name, another identity.
        fs::rename(root.path.join("sub"), dir.0.join("away")).unwrap();
        fs::create_dir(root.path.join("sub")).unwrap();
        assert_eq!(reverify(&chain), Err(Refusal::OutsideRoot));
        fs::remove_dir(root.path.join("sub")).unwrap();
        fs::rename(dir.0.join("away"), root.path.join("sub")).unwrap();
        assert_eq!(reverify(&chain), Ok(()));
        fs::remove_dir_all(&root.path).unwrap();
        assert_eq!(
            reverify(&chain),
            Err(Refusal::RootUnavailable(UnavailableReason::Missing))
        );
    }

    #[test]
    fn a_failed_temporary_write_leaves_the_target_and_no_temporary_file() {
        if platform::current_uid() == 0 {
            eprintln!("skipped: permission bits do not stop the superuser from writing");
            return;
        }
        let (_dir, root) = dir("partial");
        fs::create_dir(root.path.join("ro")).unwrap();
        fs::write(root.path.join("ro").join("a.md"), b"before").unwrap();
        fs::set_permissions(root.path.join("ro"), fs::Permissions::from_mode(0o500)).unwrap();
        let temporary = root.path.join("ro").join(".a.md.x.overcoil-write");
        let refused = write_temporary(&temporary, b"after", None);
        fs::set_permissions(root.path.join("ro"), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(refused, Err(Refusal::Io(_))));
        assert_eq!(
            fs::read(root.path.join("ro").join("a.md")).unwrap(),
            b"before"
        );
        let names: Vec<_> = fs::read_dir(root.path.join("ro"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["a.md"]);
    }

    #[test]
    fn temporary_names_are_never_command_files() {
        let name = temporary_name("log-report.md").unwrap();
        assert!(name.starts_with(".log-report.md."));
        assert!(!name.ends_with(".md"));
        assert_ne!(name, temporary_name("log-report.md").unwrap());
    }

    #[test]
    fn leftover_names_are_exactly_the_temporary_names() {
        for _ in 0..8 {
            assert!(is_leftover_name(&temporary_name("log-report.md").unwrap()));
        }
        assert!(is_leftover_name(".a b.md.0123456789abcdef.overcoil-write"));
        assert!(is_leftover_name(".x.y.md.0123456789abcdef.overcoil-write"));
        for similar in [
            "log-report.md.0123456789abcdef.overcoil-write",
            ".log-report.md.0123456789abcdef.overcoil-write.bak",
            ".log-report.md.0123456789abcdef.overcoil-writes",
            ".log-report.md.0123456789ABCDEF.overcoil-write",
            ".log-report.md.0123456789abcde.overcoil-write",
            ".log-report.md.0123456789abcdef0.overcoil-write",
            ".log-report.md.0123456789abcdeg.overcoil-write",
            ".log-report.txt.0123456789abcdef.overcoil-write",
            "..md.0123456789abcdef.overcoil-write",
            ".log-report.md0123456789abcdef.overcoil-write",
            ".0123456789abcdef.overcoil-write",
            ".overcoil-write",
            "log-report.md",
        ] {
            assert!(!is_leftover_name(similar), "{similar}");
        }
    }

    /// Without the grant, a root in a protected location is refused as unavailable before
    /// anything under it is read, and its leftovers stay until a runtime with the grant starts.
    #[test]
    fn a_root_in_a_protected_location_is_left_unread_without_the_grant() {
        let (base, _) = dir("protected");
        let documents = base.0.join("Documents");
        fs::create_dir_all(documents.join("cmds")).unwrap();
        let root = Root {
            root_id: "root_00000000000000000000000001".to_owned(),
            name: "docs".to_owned(),
            path: fs::canonicalize(documents.join("cmds")).unwrap(),
        };
        let leftover = root
            .path
            .join(".log-report.md.0123456789abcdef.overcoil-write");
        fs::write(&leftover, b"x").unwrap();
        fs::set_permissions(&documents, fs::Permissions::from_mode(0o000)).unwrap();
        let home = fs::canonicalize(&base.0).unwrap();
        let unprotected = Reach::unprotected(&home);
        let refused = inspect(
            &Target {
                root: root.clone(),
                path: "log-report.md".to_owned(),
                reach: unprotected.clone(),
            },
            &Expect::Absent,
        );
        assert_eq!(
            refused,
            Err(Refusal::RootUnavailable(UnavailableReason::FullDiskAccess))
        );
        assert!(remove_leftovers(std::slice::from_ref(&root), &unprotected).is_empty());
        fs::set_permissions(&documents, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(leftover.exists());
        assert_eq!(
            remove_leftovers(std::slice::from_ref(&root), &Reach::Everywhere),
            vec![leftover.clone()]
        );
    }
}
