//! Walking registered roots and classifying the command files they hold (`ARCHITECTURE.md` §8.1).
//!
//! A scan reads every `.md` file under each available root, bounded in depth and count, skipping
//! symbolic links, trash folders, dependency and build directories and saved-examples folders. Each file is
//! parsed by the `format` crate as format version 1 or 2 and classified by the `protocol` area's
//! catalogue states; two files that claim one ID are both `identity_conflict`, whatever their
//! versions. What the store knew about earlier scans
//! is reconciled separately, so a scan alone never says what is missing.
//!
//! A rescan after file-system events finds what a scan would if nothing outside the changed
//! directories changed: it walks only those, keeps every other entry of the catalogue it
//! follows, and keeps a file's entry unread only when the file's identity and times are the ones
//! the entry was stamped with, a stamp given only to a read that came late enough after the
//! file's last change (`SETTLE_MS`). A file whose stamp is unknown is always read.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use overcoil_format::{
    DiagnosticCode, Document, MAX_FILE_SIZE, RevisionHasher, Severity, TextCursor, examples_folder,
    file_too_large, full_file_revision, parse_document,
};
use overcoil_protocol::ops::CatalogueState;

use crate::entry::{Catalogue, Entry, FileIdentity, Stamp};
use crate::root::{Availability, Root, RootStatus, UnavailableReason, availability};

/// How deep below a root the walk goes.
pub const MAX_DEPTH: usize = 32;

/// How many command files one root contributes before the walk stops and the root is reported
/// as truncated. Scan work is bounded (`ARCHITECTURE.md` §8.1).
pub const MAX_FILES: usize = 10_000;

/// Directory names the walk skips by default: dependency and build output, and version
/// control. A root the options name in [`ScanOptions::reading_skipped`] has them walked too.
pub const DEFAULT_SKIPPED_DIRECTORIES: &[&str] = &[
    ".build",
    ".cache",
    ".git",
    ".hg",
    ".svn",
    ".venv",
    "DerivedData",
    "Pods",
    "__pycache__",
    "build",
    "dist",
    "node_modules",
    "target",
    "vendor",
    "venv",
];

/// Directory names the walk always skips, at any depth below a root and whatever
/// [`ScanOptions::reading_skipped`] names: trash folders, `.trash` where Obsidian keeps deleted
/// notes and `.Trash` where macOS does, compared as bytes. A file a person deleted is no command.
pub const TRASH_DIRECTORIES: &[&str] = &[".trash", ".Trash"];

/// Whether a directory name is a trash folder's ([`TRASH_DIRECTORIES`]).
fn is_trash(name: &str) -> bool {
    TRASH_DIRECTORIES.contains(&name)
}

/// How long after a file's last change, in milliseconds, a scan must read it for the file's
/// times to vouch for its bytes on a later rescan. A file-system clock may count in ticks as
/// coarse as 2 seconds, so a second write in the tick of the first leaves the times as they
/// were; a read a full tick later has seen every write that shares them.
pub const SETTLE_MS: i64 = 2_000;

/// What a scan may read and how far it goes.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub skipped_directories: Vec<String>,
    /// The roots, by the path their registration recorded, whose skipped directories the walk
    /// reads too: the settings file's `catalogue.skip_dependency_folders` the person turned off
    /// for them. Every other root skips them.
    pub reading_skipped: BTreeSet<PathBuf>,
    pub max_depth: usize,
    pub max_files: usize,
    /// Roots the caller may not read now, by root ID, with the reason each is unavailable. A
    /// withheld root is reported unavailable with that reason and nothing under it is read.
    pub withheld: BTreeMap<String, UnavailableReason>,
    /// The wall-clock time the scan reads at, in milliseconds since the Unix epoch, which
    /// decides whether a file it reads gets a [`Stamp`] (`SETTLE_MS`). With none, no entry
    /// gets one, so a later rescan reads every file it lists again.
    pub now_ms: Option<i64>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl ScanOptions {
    /// Whether the walk skips the skipped directories under the root at `root`.
    pub fn skips_under(&self, root: &Path) -> bool {
        !self.reading_skipped.contains(root)
    }

    /// The default bounds and skipped directories, with no clock.
    pub fn new() -> Self {
        Self {
            skipped_directories: DEFAULT_SKIPPED_DIRECTORIES
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            reading_skipped: BTreeSet::new(),
            max_depth: MAX_DEPTH,
            max_files: MAX_FILES,
            withheld: BTreeMap::new(),
            now_ms: None,
        }
    }
}

/// What one scan found: each root's status and every file it read, classified, with identity
/// conflicts marked. Within a root, a directory's files come before its subdirectories, each in
/// name order.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    pub roots: Vec<RootStatus>,
    pub entries: Vec<Entry>,
    /// How many files the scan read. Every other entry it holds a [`rescan`] kept from the
    /// earlier catalogue without reading the file.
    pub read: usize,
}

/// Reads every command file under the roots. A root that cannot be read contributes no entries
/// and is reported unavailable, never dropped.
pub fn scan(roots: &[Root], options: &ScanOptions) -> Scan {
    let mut builder = Builder::new(options, None);
    for root in roots {
        builder.whole(root);
    }
    builder.finish()
}

/// What [`scan`] finds when nothing outside the `changed` paths changed since `previous` was
/// built, reading only what may have: a root no changed path is at, above or below keeps its
/// status and its entries from `previous`; in any other root every directory or file a changed
/// path names is walked again with everything below it, and every other entry is kept. A file
/// whose [`Stamp`] in `previous` is the one it has now is kept unread; a file with none is read.
///
/// A root is walked whole instead when a changed path is the root or above it, when `previous`
/// doesn't list it or didn't list it available, when its walk stopped at the file bound, or when
/// what it would hold reaches that bound, so its bounds are decided as a scan decides them.
pub fn rescan(
    roots: &[Root],
    options: &ScanOptions,
    previous: &Catalogue,
    changed: &[PathBuf],
) -> Scan {
    let mut builder = Builder::new(options, Some(previous));
    for root in roots {
        let mut whole = false;
        let mut below: Vec<String> = Vec::new();
        for path in changed {
            if let Ok(relative) = path.strip_prefix(&root.path) {
                let relative = slashed(relative);
                if relative.is_empty() {
                    whole = true;
                } else {
                    below.push(relative);
                }
            } else if root.path.starts_with(path) {
                whole = true;
            }
        }
        let Some(status) = previous
            .roots
            .iter()
            .find(|status| status.root.root_id == root.root_id)
        else {
            builder.whole(root);
            continue;
        };
        if !whole && below.is_empty() {
            builder.keep(root, status);
            continue;
        }
        if whole
            || status.truncated
            || status.availability != Availability::Available
            || builder.availability(root) != Availability::Available
        {
            builder.whole(root);
            continue;
        }
        let below = outermost(below);
        let mut truncated = false;
        let mut files = Vec::new();
        for relative in &below {
            let absolute = root.path.join(relative);
            let Ok(meta) = fs::symlink_metadata(&absolute) else {
                continue;
            };
            if !through_directories(&root.path, relative) {
                continue;
            }
            if meta.is_dir() && is_walked(&root.path, relative, options) {
                let depth = relative.split('/').count();
                let skipping = options.skips_under(&root.path);
                files.extend(walk(&absolute, depth, options, skipping, &mut truncated));
            } else if meta.is_file() && is_scanned(&root.path, relative, options) {
                files.push(absolute);
            }
        }
        let kept: Vec<&Entry> = builder
            .kept(root)
            .filter(|entry| !below.iter().any(|relative| within(&entry.path, relative)))
            .collect();
        if truncated || kept.len() + files.len() >= options.max_files {
            builder.whole(root);
            continue;
        }
        let kept: Vec<Entry> = kept.into_iter().cloned().collect();
        builder.root_from(root, kept, files);
    }
    builder.finish()
}

/// How many directories of one root [`drifted`] names before it names the root instead, so a
/// rescan after many changes walks the root once rather than each directory apart.
pub const DRIFTED_DIRECTORIES: usize = 64;

/// The directories under `roots` where a command file differs from what `served` holds, found
/// without opening a file: the walk of a scan, then each command file's identity and times
/// compared with the stamp its entry carries. A file the walk finds that `served` doesn't list,
/// lists as missing, lists with no stamp or lists with another stamp, and an entry not already
/// missing whose file the walk doesn't find, each name the directory the file is or was in; a
/// [`rescan`] below them finds what a scan would. A root is named itself when `served` doesn't
/// list it, when whether its walk stopped at the file bound differs, or when more than
/// [`DRIFTED_DIRECTORIES`] of its directories would be. A root withheld by the options or
/// unavailable now, and one `served` lists unavailable, is left out: whether a root can be read
/// is the caller's to compare.
///
/// An unchanged root names nothing, so the check that calls this reads no file and parses
/// nothing. A stamp is only given to a read late enough after the file's last change
/// ([`SETTLE_MS`]), so a later write changes it, and an entry without one, such as a managed
/// write's, is named once and stamped by that rescan.
pub fn drifted(roots: &[Root], options: &ScanOptions, served: &Catalogue) -> Vec<PathBuf> {
    let mut changed = Vec::new();
    for root in roots {
        let Some(status) = served
            .roots
            .iter()
            .find(|status| status.root.root_id == root.root_id)
        else {
            changed.push(root.path.clone());
            continue;
        };
        if options.withheld.contains_key(&root.root_id)
            || status.availability != Availability::Available
            || availability(root) != Availability::Available
        {
            continue;
        }
        let mut listed: BTreeMap<&str, &Entry> = served
            .entries
            .iter()
            .filter(|entry| {
                entry.root.root_id == root.root_id && entry.state != CatalogueState::Missing
            })
            .map(|entry| (entry.path.as_str(), entry))
            .collect();
        let mut truncated = false;
        let mut directories: BTreeSet<PathBuf> = BTreeSet::new();
        let directory_of = |absolute: &Path| {
            absolute
                .parent()
                .map_or_else(|| root.path.clone(), Path::to_path_buf)
        };
        let skipping = options.skips_under(&root.path);
        for absolute in walk(&root.path, 0, options, skipping, &mut truncated) {
            let Ok(relative) = absolute.strip_prefix(&root.path) else {
                continue;
            };
            let now = fs::symlink_metadata(&absolute)
                .ok()
                .map(|meta| stamp_of(&meta));
            let same = listed
                .remove(slashed(relative).as_str())
                .is_some_and(|entry| entry.stamp.is_some() && entry.stamp == now);
            if !same {
                directories.insert(directory_of(&absolute));
            }
        }
        for entry in listed.values() {
            directories.insert(directory_of(&entry.absolute));
        }
        if truncated != status.truncated || directories.len() > DRIFTED_DIRECTORIES {
            changed.push(root.path.clone());
        } else {
            changed.extend(directories);
        }
    }
    changed
}

/// A relative path with `/` separators.
fn slashed(relative: &Path) -> String {
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Whether every directory on the way from `root` to `relative` is a directory and not a
/// symbolic link, as the walk only ever descends into those.
fn through_directories(root: &Path, relative: &str) -> bool {
    let mut dir = root.to_path_buf();
    let components: Vec<&str> = relative.split('/').collect();
    let Some((_, directories)) = components.split_last() else {
        return false;
    };
    directories.iter().all(|directory| {
        dir.push(directory);
        fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir())
    })
}

/// Whether `path` is `directory` or below it.
fn within(path: &str, directory: &str) -> bool {
    path.strip_prefix(directory)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The paths none of the others is at or above, each once.
fn outermost(mut paths: Vec<String>) -> Vec<String> {
    paths.sort();
    paths.dedup();
    let all = paths.clone();
    paths.retain(|path| !all.iter().any(|other| other != path && within(path, other)));
    paths
}

/// The order a walk lists a root's files in: a directory's files before its subdirectories,
/// each in name order.
fn walk_order(path: &str) -> Vec<(bool, &str)> {
    let mut components: Vec<(bool, &str)> = path.split('/').map(|name| (true, name)).collect();
    if let Some(file) = components.last_mut() {
        file.0 = false;
    }
    components
}

/// A scan being built root by root.
struct Builder<'a> {
    options: &'a ScanOptions,
    previous: Option<&'a Catalogue>,
    /// The entries of `previous` that carry a stamp, by root ID and path.
    stamped: BTreeMap<(&'a str, &'a str), &'a Entry>,
    roots: Vec<RootStatus>,
    entries: Vec<Entry>,
    read: usize,
}

impl<'a> Builder<'a> {
    fn new(options: &'a ScanOptions, previous: Option<&'a Catalogue>) -> Self {
        let stamped = previous
            .into_iter()
            .flat_map(|catalogue| &catalogue.entries)
            .filter(|entry| entry.stamp.is_some())
            .map(|entry| ((entry.root.root_id.as_str(), entry.path.as_str()), entry))
            .collect();
        Self {
            options,
            previous,
            stamped,
            roots: Vec::new(),
            entries: Vec::new(),
            read: 0,
        }
    }

    fn availability(&self, root: &Root) -> Availability {
        match self.options.withheld.get(&root.root_id) {
            Some(reason) => Availability::Unavailable(*reason),
            None => availability(root),
        }
    }

    /// The entries of `previous` a scan of the root would hold again if nothing changed: every
    /// one but those of files that are gone, under a root that was available.
    fn kept(&self, root: &Root) -> impl Iterator<Item = &'a Entry> + use<'a> {
        let available = self.previous.is_some_and(|catalogue| {
            catalogue.roots.iter().any(|status| {
                status.root.root_id == root.root_id
                    && status.availability == Availability::Available
            })
        });
        let root_id = root.root_id.clone();
        self.previous
            .into_iter()
            .flat_map(|catalogue| &catalogue.entries)
            .filter(move |entry| {
                available && entry.root.root_id == root_id && entry.state != CatalogueState::Missing
            })
    }

    /// The root as `previous` holds it, read not at all.
    fn keep(&mut self, root: &Root, status: &RootStatus) {
        let mut kept: Vec<Entry> = self.kept(root).cloned().collect();
        kept.sort_by(|a, b| walk_order(&a.path).cmp(&walk_order(&b.path)));
        self.entries.extend(kept);
        self.roots.push(RootStatus {
            root: root.clone(),
            ..status.clone()
        });
    }

    /// The root walked whole.
    fn whole(&mut self, root: &Root) {
        let availability = self.availability(root);
        let mut truncated = false;
        if availability == Availability::Available {
            let skipping = self.options.skips_under(&root.path);
            let files = walk(&root.path, 0, self.options, skipping, &mut truncated);
            for absolute in files {
                if let Some(entry) = self.file(root, absolute) {
                    self.entries.push(entry);
                }
            }
        }
        self.roots.push(RootStatus {
            root: root.clone(),
            availability,
            truncated,
        });
    }

    /// An available root from the entries kept and the files to look at again, in walk order.
    fn root_from(&mut self, root: &Root, kept: Vec<Entry>, files: Vec<PathBuf>) {
        let mut entries = kept;
        for absolute in files {
            if let Some(entry) = self.file(root, absolute) {
                entries.push(entry);
            }
        }
        entries.sort_by(|a, b| walk_order(&a.path).cmp(&walk_order(&b.path)));
        self.entries.extend(entries);
        self.roots.push(RootStatus {
            root: root.clone(),
            availability: Availability::Available,
            truncated: false,
        });
    }

    /// One file the walk listed: the entry `previous` holds for it when the file's stamp is the
    /// one that entry carries, otherwise the file read and classified. None for a file deleted
    /// since the walk, which the next scan settles.
    fn file(&mut self, root: &Root, absolute: PathBuf) -> Option<Entry> {
        let relative = absolute.strip_prefix(&root.path).ok()?;
        let path = slashed(relative);
        // Taken before the open, so a change that makes the file readable after a refused open
        // is one its stamp doesn't vouch for.
        let seen = fs::symlink_metadata(&absolute).ok();
        let (handle, stamp) = match open(&absolute) {
            Ok(opened) => opened,
            // Deleted between the walk and the read: the next scan settles it.
            Err(source) if source.kind() == io::ErrorKind::NotFound => return None,
            Err(_) => {
                self.read += 1;
                let mut entry = unreadable(root.clone(), path, absolute);
                entry.stamp = seen
                    .map(|meta| stamp_of(&meta))
                    .filter(|stamp| settled(stamp, self.options.now_ms));
                return Some(entry);
            }
        };
        // A file that could not be opened is never kept unread once it opens.
        if let Some(kept) = self.stamped.get(&(root.root_id.as_str(), path.as_str()))
            && kept.stamp == Some(stamp)
            && kept.state != CatalogueState::Unavailable
        {
            return Some((*kept).clone());
        }
        self.read += 1;
        let mut entry = match read(handle, stamp.identity.size) {
            Ok(Read::Whole(bytes)) => {
                classify(root.clone(), path, absolute, bytes, Some(stamp.identity))
            }
            Ok(Read::TooLarge(held)) => {
                too_large(root.clone(), path, absolute, held, stamp.identity)
            }
            Err(source) if source.kind() == io::ErrorKind::NotFound => return None,
            Err(_) => return Some(unreadable(root.clone(), path, absolute)),
        };
        entry.stamp = Some(stamp).filter(|stamp| settled(stamp, self.options.now_ms));
        Some(entry)
    }

    fn finish(mut self) -> Scan {
        mark_conflicts(&mut self.entries);
        Scan {
            roots: self.roots,
            entries: self.entries,
            read: self.read,
        }
    }
}

/// Whether a file read at `now_ms` with this stamp was read at least [`SETTLE_MS`] after its
/// later time; never without a clock.
fn settled(stamp: &Stamp, now_ms: Option<i64>) -> bool {
    let millis = |(seconds, nanoseconds): (i64, i64)| {
        seconds
            .saturating_mul(1_000)
            .saturating_add(nanoseconds / 1_000_000)
    };
    let last = millis(stamp.modified).max(millis(stamp.changed));
    now_ms.is_some_and(|now| now.saturating_sub(last) >= SETTLE_MS)
}

/// Whether a file name is a command file's: it ends in `.md` with a non-empty stem, compared as
/// bytes like the examples folder rule of `spec/format/digests.md`.
fn is_command_file_name(name: &str) -> bool {
    examples_folder(name).is_some()
}

/// Whether a scan with these options reads the file at `relative` below `root`: its name is a
/// command file's, it is no deeper than the walk goes, and no directory on the way is one the
/// walk skips, whether a trash folder, a skipped name or a saved-examples folder beside a `.md`
/// sibling. The
/// path's components are `/`-separated and assumed free of `.`, `..` and empty segments. A
/// managed write refuses a path this is false for, so it never creates a file the catalogue
/// cannot see.
pub fn is_scanned(root: &Path, relative: &str, options: &ScanOptions) -> bool {
    let components: Vec<&str> = relative.split('/').collect();
    let Some((file, directories)) = components.split_last() else {
        return false;
    };
    is_command_file_name(file) && walks_through(root, directories, options)
}

/// Whether a scan with these options reads the directory at `relative` below `root`, the root
/// itself when `relative` is empty: no deeper than the walk goes, and neither it nor a directory
/// on the way is one the walk skips. A change inside a directory this is false for can't change
/// what a scan finds, so the runtime reconciles nothing for it. The components follow
/// [`is_scanned`]'s rules, and a symbolic link is judged by its name alone: a file-system event
/// names the directory a change happened in, never a link to it.
pub fn is_walked(root: &Path, relative: &str, options: &ScanOptions) -> bool {
    let directories: Vec<&str> = if relative.is_empty() {
        Vec::new()
    } else {
        relative.split('/').collect()
    };
    walks_through(root, &directories, options)
}

/// Whether the walk descends from `root` through each of `directories` in turn, reading the last.
fn walks_through(root: &Path, directories: &[&str], options: &ScanOptions) -> bool {
    if directories.len() > options.max_depth {
        return false;
    }
    let skipping = options.skips_under(root);
    let mut dir = root.to_path_buf();
    for directory in directories {
        if is_trash(directory) {
            return false;
        }
        if skipping
            && options
                .skipped_directories
                .iter()
                .any(|skipped| skipped == directory)
        {
            return false;
        }
        if let Some(stem) = directory.strip_suffix(".examples")
            && fs::symlink_metadata(dir.join(format!("{stem}.md"))).is_ok()
        {
            return false;
        }
        dir.push(directory);
    }
    true
}

/// The command files directly in `dir` and the subdirectories the walk descends into, each in
/// name order, leaving out trash folders, and the skipped directories when `skipping`. A symbolic link is neither. Each child's type is the directory's own record of it
/// where the volume keeps one, so a level of many files costs one read of the directory and no
/// call per file.
fn read_level(
    dir: &Path,
    depth: usize,
    options: &ScanOptions,
    skipping: bool,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let Ok(children) = fs::read_dir(dir) else {
        return (Vec::new(), Vec::new());
    };
    let mut children: Vec<(PathBuf, fs::FileType)> = children
        .flatten()
        .filter_map(|child| Some((child.path(), child.file_type().ok()?)))
        .collect();
    children.sort_by(|a, b| a.0.cmp(&b.0));
    let examples: BTreeSet<String> = children
        .iter()
        .filter_map(|(path, _)| path.file_name())
        .filter_map(|name| examples_folder(&name.to_string_lossy()))
        .collect();
    let mut files = Vec::new();
    let mut subdirectories = Vec::new();
    for (path, file_type) in children {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if depth < options.max_depth
                && !examples.contains(&name)
                && !is_trash(&name)
                && !(skipping && options.skipped_directories.contains(&name))
            {
                subdirectories.push(path);
            }
        } else if file_type.is_file() && is_command_file_name(&name) {
            files.push(path);
        }
    }
    (files, subdirectories)
}

/// Every command file under `dir`, which is `depth` directories below its root, stopping at the
/// options' bounds, leaving out the skipped directories when `skipping`.
fn walk(
    dir: &Path,
    depth: usize,
    options: &ScanOptions,
    skipping: bool,
    truncated: &mut bool,
) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), depth)];
    while let Some((dir, depth)) = pending.pop() {
        let (found, subdirectories) = read_level(&dir, depth, options, skipping);
        for path in found {
            if files.len() >= options.max_files {
                *truncated = true;
                return files;
            }
            files.push(path);
        }
        // The stack pops the last entry first, so the subdirectories go on in reverse to come
        // out in name order.
        for subdirectory in subdirectories.into_iter().rev() {
            pending.push((subdirectory, depth + 1));
        }
    }
    files
}

/// Every directory the walk reads under `root`, the root first: the directories a command file
/// the catalogue lists can be in, so the only ones a managed write can write into. Unlike a
/// scan, it is not bounded by the file count.
pub fn directories(root: &Path, options: &ScanOptions) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    let skipping = options.skips_under(root);
    let mut pending: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = pending.pop() {
        let (_, subdirectories) = read_level(&dir, depth, options, skipping);
        for subdirectory in subdirectories.into_iter().rev() {
            pending.push((subdirectory, depth + 1));
        }
        directories.push(dir);
    }
    directories
}

/// How much of a file the scan read: all of it, or, for a file longer than the format's size
/// limit, the bytes before the limit and where the whole ends, with its revision.
enum Read {
    Whole(Vec<u8>),
    TooLarge(TooLarge),
}

/// A file longer than [`MAX_FILE_SIZE`], read through once without being held.
struct TooLarge {
    /// The first [`MAX_FILE_SIZE`] bytes, where the size diagnostic's span starts.
    prefix: Vec<u8>,
    /// Where the whole file ends, as a span's position counts it.
    end: TextCursor,
    revision: String,
}

/// How much of a longer file is read at a time while its revision is taken.
const CHUNK: usize = 64 * 1024;

/// Opens a file and stamps it from the handle, so the stamp, the identity and the bytes a read
/// takes through that handle are the same file's.
fn open(path: &Path) -> io::Result<(File, Stamp)> {
    let file = File::open(path)?;
    let stamp = stamp_of(&file.metadata()?);
    Ok((file, stamp))
}

/// A file's identity and times as its metadata gives them.
fn stamp_of(meta: &fs::Metadata) -> Stamp {
    Stamp {
        identity: FileIdentity {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
        },
        modified: (meta.mtime(), meta.mtime_nsec()),
        changed: (meta.ctime(), meta.ctime_nsec()),
    }
}

/// Reads an open file of `size` bytes, as its handle's metadata gave it. At most the size limit
/// and one byte more are held: a longer file is refused by its length alone, and the rest of it
/// only goes through the revision, which `spec/format/digests.md` defines for every file so a
/// managed write can name the revision it replaces.
fn read(mut file: File, size: u64) -> io::Result<Read> {
    let limit = MAX_FILE_SIZE as u64;
    let mut bytes = Vec::with_capacity(usize::try_from(size.min(limit + 1)).unwrap_or(0));
    (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() <= MAX_FILE_SIZE {
        return Ok(Read::Whole(bytes));
    }
    let mut revision = RevisionHasher::new();
    revision.update(&bytes);
    let mut end = TextCursor::new();
    end.update(&bytes);
    bytes.truncate(MAX_FILE_SIZE);
    let mut chunk = vec![0; CHUNK];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                let piece = chunk.get(..count).unwrap_or_default();
                revision.update(piece);
                end.update(piece);
            }
            Err(source) if source.kind() == io::ErrorKind::Interrupted => {}
            Err(source) => return Err(source),
        }
    }
    let held = TooLarge {
        prefix: bytes,
        end,
        revision: revision.finish(),
    };
    Ok(Read::TooLarge(held))
}

/// A file longer than the size limit: `invalid` with the diagnostic parsing its bytes gives,
/// taken from its length, and its revision.
fn too_large(
    root: Root,
    path: String,
    absolute: PathBuf,
    held: TooLarge,
    identity: FileIdentity,
) -> Entry {
    Entry {
        root,
        path,
        absolute,
        state: CatalogueState::Invalid,
        id: None,
        name: None,
        title: None,
        risk: None,
        tags: Vec::new(),
        full_file_revision: Some(held.revision),
        executable_digest: None,
        schema_digest: None,
        identity: Some(identity),
        stamp: None,
        command: None,
        version_2: None,
        diagnostics: file_too_large(held.end.offset()).into_iter().collect(),
        end: Some(held.end),
        bytes: held.prefix,
    }
}

/// Parses one file and classifies it: a valid file of format version 1 or 2 is `valid` with its
/// identity and digests, a file that declares another version `unsupported_version`, and any
/// other `invalid`. The digests exist only for a valid file, each of its own version.
pub fn classify(
    root: Root,
    path: String,
    absolute: PathBuf,
    bytes: Vec<u8>,
    identity: Option<FileIdentity>,
) -> Entry {
    let parsed = parse_document(&bytes);
    let full_file_revision = Some(full_file_revision(&bytes));
    let unsupported = parsed.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::FormatVersionUnsupported
            && diagnostic.severity == Severity::Error
    });
    let Some(document) = parsed.document else {
        return Entry {
            root,
            path,
            absolute,
            state: if unsupported {
                CatalogueState::UnsupportedVersion
            } else {
                CatalogueState::Invalid
            },
            id: None,
            name: None,
            title: None,
            risk: None,
            tags: Vec::new(),
            full_file_revision,
            executable_digest: None,
            schema_digest: None,
            identity,
            stamp: None,
            command: None,
            version_2: None,
            diagnostics: parsed.diagnostics,
            end: None,
            bytes,
        };
    };
    let executable_digest = Some(document.executable_digest());
    let schema_digest = Some(document.schema_digest());
    let (id, name, title, risk, tags, command, version_2) = match document {
        Document::V1(command) => {
            let fm = &command.frontmatter;
            (
                fm.id.clone(),
                fm.name.clone(),
                fm.title.clone(),
                fm.risk,
                fm.tags.clone().unwrap_or_default(),
                Some(*command),
                None,
            )
        }
        Document::V2(command) => {
            let fm = &command.frontmatter;
            (
                fm.id.clone(),
                fm.name.clone(),
                fm.title.clone(),
                fm.risk,
                fm.tags.clone().unwrap_or_default(),
                None,
                Some(command),
            )
        }
    };
    Entry {
        root,
        path,
        absolute,
        state: CatalogueState::Valid,
        id: Some(id),
        name: Some(name),
        title: Some(title),
        risk: Some(risk),
        tags,
        full_file_revision,
        executable_digest,
        schema_digest,
        identity,
        stamp: None,
        command,
        version_2,
        diagnostics: parsed.diagnostics,
        end: None,
        bytes,
    }
}

/// A file the walk listed but the runtime could not read.
fn unreadable(root: Root, path: String, absolute: PathBuf) -> Entry {
    Entry {
        root,
        path,
        absolute,
        state: CatalogueState::Unavailable,
        id: None,
        name: None,
        title: None,
        risk: None,
        tags: Vec::new(),
        full_file_revision: None,
        executable_digest: None,
        schema_digest: None,
        identity: None,
        stamp: None,
        command: None,
        version_2: None,
        diagnostics: Vec::new(),
        end: None,
        bytes: Vec::new(),
    }
}

/// Marks every present entry whose ID another present entry also claims.
pub fn mark_conflicts(entries: &mut [Entry]) {
    let mut claimed: BTreeSet<&str> = BTreeSet::new();
    let mut conflicting: BTreeSet<String> = BTreeSet::new();
    for entry in entries.iter().filter(|entry| entry.is_present()) {
        if let Some(id) = entry.id.as_deref()
            && !claimed.insert(id)
        {
            conflicting.insert(id.to_owned());
        }
    }
    for entry in entries.iter_mut().filter(|entry| entry.is_present()) {
        if entry.id.as_ref().is_some_and(|id| conflicting.contains(id)) {
            entry.state = CatalogueState::IdentityConflict;
        } else if entry.state == CatalogueState::IdentityConflict {
            entry.state = CatalogueState::Valid;
        }
    }
}
