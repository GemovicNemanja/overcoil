//! Admitting a run's artifacts: `spec/results/run-directories.md` (Admitting artifacts, What an
//! artifact carries).
//!
//! [`scan`] walks the artifact directory once, bounded, without following a symbolic link;
//! [`decide`] is the pure decision the fixtures pin: which entries are kept, which are removed,
//! and the diagnostics; [`remove_unkept`] deletes everything the decision did not keep; and
//! [`media_type`] names a file's type from its final extension. Nothing here follows a path a
//! command supplied, and nothing reaches outside the directory it was given.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use overcoil_format::Severity;

use crate::diagnostic::{ResultsDiagnostic, ResultsDiagnosticCode};

/// The walk's entry bound.
pub const MAX_ENTRIES: usize = 10_000;

/// The walk's depth bound, in path segments: a file directly in the directory has depth 1.
pub const MAX_DEPTH: usize = 32;

/// The artifact budget, in bytes, when the person set no lower one.
pub const BUDGET_BYTES: u64 = 1_073_741_824;

/// The kinds of entry a walk tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A regular file, the only kind an artifact can be.
    File,
    /// A directory, which is walked into and is never an artifact itself.
    Directory,
    /// A symbolic link, which is neither followed nor kept.
    Symlink,
    /// Anything else: a pipe, a socket, a device.
    Other,
}

/// One entry under the artifact directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The path relative to the directory, `/`-separated.
    pub path: String,
    pub kind: EntryKind,
    /// The size the walk observed; zero for anything but a regular file.
    pub size: u64,
}

impl Entry {
    fn depth(&self) -> usize {
        self.path.split('/').count()
    }
}

/// The walk's bounds, which the fixtures set per case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub max_entries: usize,
    pub max_depth: usize,
}

impl Bounds {
    /// The bounds Overcoil walks with.
    pub const RUNTIME: Self = Self {
        max_entries: MAX_ENTRIES,
        max_depth: MAX_DEPTH,
    };
}

/// What admission decided for one directory.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Decision {
    /// The regular files kept, in byte order of their paths.
    pub kept: Vec<Entry>,
    /// Every other entry that is not a directory, in the same order: never admitted, removed.
    pub removed: Vec<String>,
    /// At most one diagnostic per rule, in the order the rules are stated.
    pub diagnostics: Vec<ResultsDiagnostic>,
}

/// Byte order of two relative paths.
fn by_path(a: &Entry, b: &Entry) -> Ordering {
    a.path.as_bytes().cmp(b.path.as_bytes())
}

/// Decides one directory: entries in byte order of their paths; those past either bound are not
/// admitted (`artifact_count_exceeded`); entries that are not regular files are not admitted
/// (`artifact_entry_skipped`, naming how many); regular files are kept while they fit in
/// `budget_remaining`, and the first that doesn't, with every file after it, is refused
/// (`artifact_budget_exhausted`, naming `budget`). Directories count towards the entry bound and
/// are neither kept nor reported.
pub fn decide(
    mut entries: Vec<Entry>,
    budget_remaining: u64,
    budget: u64,
    bounds: Bounds,
) -> Decision {
    entries.sort_by(by_path);
    let mut decision = Decision::default();
    let mut remaining = budget_remaining;
    let mut exceeded = false;
    let mut skipped = 0usize;
    let mut exhausted = false;
    for (index, entry) in entries.into_iter().enumerate() {
        let beyond = index >= bounds.max_entries || entry.depth() > bounds.max_depth;
        match entry.kind {
            EntryKind::Directory => {
                exceeded |= beyond;
            }
            _ if beyond => {
                exceeded = true;
                decision.removed.push(entry.path);
            }
            EntryKind::Symlink | EntryKind::Other => {
                skipped += 1;
                decision.removed.push(entry.path);
            }
            EntryKind::File => {
                if !exhausted && entry.size <= remaining {
                    remaining -= entry.size;
                    decision.kept.push(entry);
                } else {
                    exhausted = true;
                    decision.removed.push(entry.path);
                }
            }
        }
    }
    if exceeded {
        decision.diagnostics.push(diagnostic(
            ResultsDiagnosticCode::ArtifactCountExceeded,
            Severity::Warning,
            format!(
                "Entries past the artifact walk\u{2019}s bounds ({} entries, {} levels) were not kept.",
                bounds.max_entries, bounds.max_depth
            ),
        ));
    }
    if skipped > 0 {
        decision.diagnostics.push(diagnostic(
            ResultsDiagnosticCode::ArtifactEntrySkipped,
            Severity::Warning,
            format!(
                "{skipped} {} not a regular file and not kept: a symbolic link is never followed.",
                if skipped == 1 {
                    "entry was"
                } else {
                    "entries were"
                }
            ),
        ));
    }
    if exhausted {
        decision.diagnostics.push(diagnostic(
            ResultsDiagnosticCode::ArtifactBudgetExhausted,
            Severity::Error,
            format!(
                "The artifact budget of {budget} bytes is spent, so later artifacts were not kept; \
                 nothing already kept was deleted to make room."
            ),
        ));
    }
    decision
}

fn diagnostic(
    code: ResultsDiagnosticCode,
    severity: Severity,
    message: String,
) -> ResultsDiagnostic {
    ResultsDiagnostic {
        code,
        severity,
        field: None,
        message: Some(message),
    }
}

/// The order a directory's entries are walked in, so the walk meets paths in byte order: a
/// directory's name sorts as though it ended in `/`, because every path under it does.
fn walk_key(name: &str, directory: bool) -> Vec<u8> {
    let mut key = name.as_bytes().to_vec();
    if directory {
        key.push(b'/');
    }
    key
}

/// Walks the artifact directory once, in byte order of paths, without following a symbolic
/// link. It stops after one entry past `bounds.max_entries` and never descends past one level
/// below `bounds.max_depth`, so [`decide`] sees that a bound was crossed and the walk's work stays
/// bounded. An `artifacts` that is missing, or that is not a real directory, yields nothing.
pub fn scan(dir: &Path, bounds: Bounds) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => return Ok(entries),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(entries),
        Err(error) => return Err(error),
    }
    let limit = bounds.max_entries.saturating_add(1);
    scan_into(dir, "", 1, bounds, limit, &mut entries)?;
    Ok(entries)
}

fn scan_into(
    dir: &Path,
    prefix: &str,
    depth: usize,
    bounds: Bounds,
    limit: usize,
    entries: &mut Vec<Entry>,
) -> io::Result<()> {
    let mut children = Vec::new();
    for child in fs::read_dir(dir)? {
        let child = child?;
        let name = child.file_name().to_string_lossy().into_owned();
        // `DirEntry::metadata` does not follow a symbolic link.
        let meta = child.metadata()?;
        let kind = meta.file_type();
        let kind = if kind.is_symlink() {
            EntryKind::Symlink
        } else if kind.is_dir() {
            EntryKind::Directory
        } else if kind.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        let size = if kind == EntryKind::File {
            meta.len()
        } else {
            0
        };
        children.push((
            walk_key(&name, kind == EntryKind::Directory),
            name,
            kind,
            size,
        ));
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, name, kind, size) in children {
        if entries.len() >= limit {
            return Ok(());
        }
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        entries.push(Entry {
            path: path.clone(),
            kind,
            size,
        });
        if kind == EntryKind::Directory && depth <= bounds.max_depth {
            scan_into(&dir.join(&name), &path, depth + 1, bounds, limit, entries)?;
        }
    }
    Ok(())
}

/// Deletes everything under `dir` that is not one of `kept`, without following a symbolic link:
/// a link is removed as a link, and a directory left holding nothing kept is removed with it.
/// `dir` itself stays when it is a real directory; anything else at its path is removed.
pub fn remove_unkept(dir: &Path, kept: &BTreeSet<String>) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => return fs::remove_file(dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    remove_under(dir, "", kept).map(|_| ())
}

/// Returns whether anything kept remains under `dir`.
fn remove_under(dir: &Path, prefix: &str, kept: &BTreeSet<String>) -> io::Result<bool> {
    let mut holds_kept = false;
    for child in fs::read_dir(dir)? {
        let child = child?;
        let name = child.file_name().to_string_lossy().into_owned();
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let full = child.path();
        if child.file_type()?.is_dir() {
            let inside = format!("{path}/");
            if kept
                .range(inside.clone()..)
                .next()
                .is_some_and(|k| k.starts_with(&inside))
            {
                if remove_under(&full, &path, kept)? {
                    holds_kept = true;
                } else {
                    fs::remove_dir(&full)?;
                }
            } else {
                // `remove_dir_all` removes a link inside as a link, never its target.
                fs::remove_dir_all(&full)?;
            }
        } else if kept.contains(&path) {
            holds_kept = true;
        } else {
            fs::remove_file(&full)?;
        }
    }
    Ok(holds_kept)
}

/// A file's type from its name's final extension, compared without regard to case, and never
/// from its content: a hint about the name, not evidence about the bytes.
pub fn media_type(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (stem, extension) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    Some(match extension.to_ascii_lowercase().as_str() {
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "html" => "text/html",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => return None,
    })
}
