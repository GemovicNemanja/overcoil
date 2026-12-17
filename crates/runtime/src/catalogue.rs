//! Loading the catalogue: the `catalogue` crate scans the registered roots and reconciles the
//! scan with the rows the store holds, and this module maps between the two and commits the
//! `observe` transaction of `spec/storage/transactions.md`, one per root, writing only the rows
//! whose content changed. The runtime serves the catalogue this produces: [`load`] at every
//! start and after a recovery, with the store held throughout, [`refresh`] after the decisions
//! that change what the roots hold and after lost events, a moved root or a wake, and
//! [`refresh_below`] after file-system events that name the directories they concern, and after
//! the check every `CHECK_INTERVAL` finds a file that changed without one (`crate::watching`),
//! each with the store held only to read and to commit (`ARCHITECTURE.md` §8.1).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use overcoil_catalogue::{
    Availability, Catalogue, Composition, Entry, FileIdentity, Known, Reconciled, Root, Scan,
    ScanOptions, UnavailableReason, availability, reconcile, rescan, scan,
};
use overcoil_engine::locations::{self, Reach, Volume};
use overcoil_format::{Diagnostic, examples_folder};
use overcoil_protocol::Time;
use overcoil_protocol::ops::CatalogueState;
use overcoil_store::catalogue::{CatalogueRow, NewRevision, RevisionOrigin};
use overcoil_store::chain::StoreError;
use overcoil_store::open::Store;

use crate::chain::ChainView;
use crate::digests;
use crate::server::Shared;

/// A valid flow's composition diagnostics against the catalogue that holds it
/// (`spec/format/composition.md`), located in its file; none for any other entry.
pub(crate) fn composition_diagnostics(entry: &Entry, catalogue: &Catalogue) -> Vec<Diagnostic> {
    match entry.version_2.as_deref() {
        Some(flow) if entry.flow().is_some() => Composition::from_catalogue(catalogue).check(flow),
        _ => Vec::new(),
    }
}

/// A root the chain registers, with when the registration was recorded, for `root.list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredRoot {
    pub root: Root,
    pub registered_at: Time,
}

/// Every root the current chain registers, with when each registration was recorded. In
/// lockdown these are the registrations as the store holds them, so the catalogue still shows
/// what the person reviews before recovering; nothing runs from it, since every gate refuses,
/// and no principal authenticates to write into it.
pub fn registered_roots(store: &Store) -> Result<Vec<RegisteredRoot>, StoreError> {
    let records = store.records_as_stored()?;
    Ok(ChainView::new(&records)
        .roots()
        .into_iter()
        .map(|root| RegisteredRoot {
            root: Root {
                root_id: root.payload.root_id,
                name: root.payload.name,
                path: std::path::PathBuf::from(root.payload.path),
            },
            registered_at: root.recorded_at,
        })
        .collect())
}

/// Why the runtime may not read a root now, decided before its directory is looked at: a root
/// in a protected location `reach` excludes is `full_disk_access`, and one on a volume that is
/// not mounted, or whose top folder can't be read, is `offline`
/// (`spec/environment/baseline.md`, Protected locations). None when the root may be read.
pub fn withheld(root: &Root, reach: &Reach) -> Option<UnavailableReason> {
    if !reach.may_read(&root.path) {
        return Some(UnavailableReason::FullDiskAccess);
    }
    locations::volume_of(&root.path)
        .filter(|mount_point| locations::volume_state(mount_point) != Volume::Mounted)
        .map(|_| UnavailableReason::Offline)
}

/// Whether a root can be read now: [`withheld`], then the catalogue's own check.
pub fn root_availability(root: &Root, reach: &Reach) -> Availability {
    match withheld(root, reach) {
        Some(reason) => Availability::Unavailable(reason),
        None => availability(root),
    }
}

/// The settings file's key that decides whether the walk skips dependency, build and
/// version-control folders.
pub const SKIP_DEPENDENCY_FOLDERS: &str = "catalogue.skip_dependency_folders";

/// The roots, by path, whose dependency, build and version-control folders the walk reads: those
/// where `catalogue.skip_dependency_folders` is false in force, its global value or, where that is
/// false, the root's folder entry's stricter one (`spec/storage/settings-file.md`, safety values).
/// The value is the chain's, never the file's, and a chain that can't be read keeps every root
/// skipping them.
pub(crate) fn reading_skipped(store: &Store, roots: &[Root]) -> BTreeSet<PathBuf> {
    use crate::settings_file::resolve::Context;
    let records = store.records().unwrap_or_default();
    roots
        .iter()
        .filter(|root| {
            let context = Context {
                folder: Some(&root.name),
                ..Context::default()
            };
            crate::settings_file::safety::in_force_bool(&records, SKIP_DEPENDENCY_FOLDERS, &context)
                == Some(false)
        })
        .map(|root| root.path.clone())
        .collect()
}

/// Scans the roots, reconciles with the store's rows, commits what changed per root and
/// returns the catalogue to serve. A root [`withheld`] under `reach` is unavailable and not read.
pub fn load(
    store: &mut Store,
    roots: &[RegisteredRoot],
    now_ms: i64,
    reach: &Reach,
) -> Result<Catalogue, StoreError> {
    let rows = store.catalogue_entries()?;
    let known = known(&rows);
    let plain: Vec<Root> = roots.iter().map(|root| root.root.clone()).collect();
    let reading = reading_skipped(store, &plain);
    let reconciled = reconcile(scan_roots(roots, reach, &reading, now_ms, None), &known);
    commit(store, &reconciled, &rows, now_ms)?;
    Ok(reconciled.catalogue)
}

/// Does what [`load`] does for the current roots without holding the store while the roots are
/// read: the rows in one hold, the scan with the store free, the commits in another hold, then
/// the catalogue served. The caller holds `Shared::writer`, so no managed write, archive,
/// restore or recovery changes the rows or the served catalogue in between. A failure is
/// reported and the previous catalogue served; the gates read the chain and the file at every
/// dispatch regardless. A catalogue served is followed by the Raycast export
/// (`crate::exports::follow`).
pub async fn refresh(shared: &Arc<Shared>, now_ms: i64) {
    reconcile_roots(shared, now_ms, None).await;
}

/// Does what [`refresh`] does, reading only below the `changed` directories file-system events
/// named and keeping the rest of the served catalogue (`overcoil_catalogue::rescan`).
pub async fn refresh_below(shared: &Arc<Shared>, now_ms: i64, changed: BTreeSet<PathBuf>) {
    reconcile_roots(shared, now_ms, Some(changed.into_iter().collect())).await;
}

async fn reconcile_roots(shared: &Arc<Shared>, now_ms: i64, changed: Option<Vec<PathBuf>>) {
    let roots = shared.roots();
    let reach = shared.reach();
    let served = shared.catalogue();
    let failed = |error: String| {
        eprintln!("overcoil-runtime: scanning the roots again failed: {error}");
        shared
            .log
            .failed(crate::runtime_log::Failure::CatalogueScan(
                crate::runtime_log::CatalogueScan::Rescan,
            ));
    };
    let plain: Vec<Root> = roots.iter().map(|root| root.root.clone()).collect();
    let read = shared
        .with_store(move |store| {
            Ok::<_, StoreError>((store.catalogue_entries()?, reading_skipped(store, &plain)))
        })
        .await;
    let (rows, reading) = match read {
        Ok(Ok(read)) => read,
        Ok(Err(error)) => return failed(error.to_string()),
        Err(error) => return failed(error),
    };
    let known = known(&rows);
    let reconciled = match tokio::task::spawn_blocking(move || {
        let changed = changed.as_deref().map(|changed| (served.as_ref(), changed));
        reconcile(
            scan_roots(&roots, &reach, &reading, now_ms, changed),
            &known,
        )
    })
    .await
    {
        Ok(reconciled) => reconciled,
        Err(error) => return failed(error.to_string()),
    };
    let committed = shared
        .with_store(move |store| {
            commit(store, &reconciled, &rows, now_ms).map(|()| reconciled.catalogue)
        })
        .await;
    match committed {
        Ok(Ok(catalogue)) => {
            shared.set_catalogue(catalogue);
            // A file the schedule move couldn't write may hold its schedules now.
            crate::schedule_moves::settle_item(shared).await;
            crate::exports::follow(shared).await;
        }
        Ok(Err(error)) => failed(error.to_string()),
        Err(error) => failed(error),
    }
}

/// What the store knew of every entry.
fn known(rows: &[CatalogueRow]) -> Vec<Known> {
    rows.iter().cloned().map(known_from_row).collect()
}

/// Scans the roots, a root [`withheld`] under `reach` reported unavailable and not read: every
/// root whole, or, with `changed`, only below the changed paths, keeping the rest of the
/// catalogue given with them.
fn scan_roots(
    roots: &[RegisteredRoot],
    reach: &Reach,
    reading_skipped: &BTreeSet<PathBuf>,
    now_ms: i64,
    changed: Option<(&Catalogue, &[PathBuf])>,
) -> Scan {
    let roots: Vec<Root> = roots.iter().map(|root| root.root.clone()).collect();
    let options = scan_options(&roots, reach, reading_skipped, Some(now_ms));
    match changed {
        Some((served, changed)) => rescan(&roots, &options, served, changed),
        None => scan(&roots, &options),
    }
}

/// The scan's default bounds, with every root [`withheld`] under `reach` named with its reason,
/// the roots whose skipped directories it reads ([`reading_skipped`]), and the clock that stamps
/// what it reads.
pub(crate) fn scan_options(
    roots: &[Root],
    reach: &Reach,
    reading_skipped: &BTreeSet<PathBuf>,
    now_ms: Option<i64>,
) -> ScanOptions {
    ScanOptions {
        reading_skipped: reading_skipped.clone(),
        withheld: roots
            .iter()
            .filter_map(|root| withheld(root, reach).map(|reason| (root.root_id.clone(), reason)))
            .collect::<BTreeMap<_, _>>(),
        now_ms,
        ..ScanOptions::new()
    }
}

/// The rows of one root the reconciliation would write: every entry's row that differs from the
/// one the store holds at its path, in anything but when it was observed.
fn changed_rows(
    reconciled: &Reconciled,
    stored: &BTreeMap<(&str, &str), &CatalogueRow>,
    root_id: &str,
    now_ms: i64,
) -> Vec<CatalogueRow> {
    reconciled
        .catalogue
        .entries
        .iter()
        .filter(|entry| entry.root.root_id == root_id)
        .map(|entry| row_from_entry(entry, now_ms))
        .filter(|row| {
            stored
                .get(&(row.root_id.as_str(), row.path.as_str()))
                .is_none_or(|stored| {
                    let unchanged = CatalogueRow {
                        observed_at: stored.observed_at,
                        ..row.clone()
                    };
                    **stored != unchanged
                })
        })
        .collect()
}

/// Commits the `observe` transaction for each root the reconciliation covers, writing only the
/// rows that changed from the `stored` ones and skipping a root with nothing to write.
fn commit(
    store: &mut Store,
    reconciled: &Reconciled,
    stored: &[CatalogueRow],
    now_ms: i64,
) -> Result<(), StoreError> {
    let stored: BTreeMap<(&str, &str), &CatalogueRow> = stored
        .iter()
        .map(|row| ((row.root_id.as_str(), row.path.as_str()), row))
        .collect();
    for status in &reconciled.catalogue.roots {
        let root_id = status.root.root_id.as_str();
        let rows = changed_rows(reconciled, &stored, root_id, now_ms);
        let retired: Vec<String> = reconciled
            .retired
            .iter()
            .filter(|retired| retired.root_id == root_id)
            .map(|retired| retired.path.clone())
            .collect();
        let revisions: Vec<NewRevision> = reconciled
            .revisions
            .iter()
            .filter(|revision| revision.root_id == root_id)
            .map(|revision| NewRevision {
                command_id: revision.command_id.clone(),
                full_file_revision: revision.full_file_revision.clone(),
                origin: RevisionOrigin::External,
                written_by: None,
                first_observed_at: now_ms,
                source: revision.bytes.clone(),
            })
            .collect();
        if rows.is_empty() && retired.is_empty() && revisions.is_empty() {
            continue;
        }
        store.observe_root(root_id, &rows, &retired, &revisions)?;
    }
    Ok(())
}

fn known_from_row(row: CatalogueRow) -> Known {
    let identity = match (row.file_device, row.file_inode, row.file_size) {
        (Some(device), Some(inode), Some(size)) => Some(FileIdentity {
            device: u64::try_from(device).unwrap_or_default(),
            inode: u64::try_from(inode).unwrap_or_default(),
            size: u64::try_from(size).unwrap_or_default(),
        }),
        _ => None,
    };
    let diagnostics: Vec<Diagnostic> =
        serde_json::from_str(&row.diagnostics_json).unwrap_or_default();
    Known {
        root_id: row.root_id,
        path: row.path,
        command_id: row.command_id,
        name: row.name,
        state: row.catalogue_state,
        full_file_revision: row.full_file_revision,
        executable_digest: row.executable_digest,
        schema_digest: row.schema_digest,
        title: row.title,
        risk: row.risk,
        tags: serde_json::from_str(&row.tags_json).unwrap_or_default(),
        diagnostics,
        identity,
    }
}

pub(crate) fn row_from_entry(entry: &Entry, now_ms: i64) -> CatalogueRow {
    let column = |value: u64| i64::try_from(value).ok();
    CatalogueRow {
        root_id: entry.root.root_id.clone(),
        path: entry.path.clone(),
        command_id: entry.id.clone(),
        name: entry.name.clone(),
        catalogue_state: entry.state,
        full_file_revision: entry.full_file_revision.clone(),
        executable_digest: entry.executable_digest.clone(),
        schema_digest: entry.schema_digest.clone(),
        title: entry.title.clone(),
        risk: entry.risk,
        tags_json: serde_json::to_string(&entry.tags).unwrap_or_else(|_| "[]".to_owned()),
        diagnostics_json: serde_json::to_string(&entry.diagnostics)
            .unwrap_or_else(|_| "[]".to_owned()),
        file_device: entry.identity.and_then(|identity| column(identity.device)),
        file_inode: entry.identity.and_then(|identity| column(identity.inode)),
        file_size: entry.identity.and_then(|identity| column(identity.size)),
        observed_at: now_ms,
    }
}

/// The `command_unavailable` reason for an entry the runtime cannot read: its root's reason
/// when the root is unavailable, `missing` for a file that is gone, `offline` otherwise.
pub fn unavailable_reason(catalogue: &Catalogue, entry: &Entry) -> &'static str {
    match catalogue
        .root(&entry.root.name)
        .map(|status| status.availability)
    {
        Some(Availability::Unavailable(reason)) => reason.as_str(),
        _ if entry.state == CatalogueState::Missing => "missing",
        _ => "offline",
    }
}

/// The examples revision of a command file's saved examples folder (`spec/results/examples.md`):
/// the SHA-256 over every regular file below the folder, in byte order of their relative paths,
/// each as its path, a NUL, its length in decimal, a NUL and its bytes. None when the folder is
/// absent or holds no regular file.
pub fn examples_revision(entry: &Entry, reach: &Reach) -> Option<String> {
    let file_name = entry.absolute.file_name()?.to_str()?;
    let folder = entry.absolute.with_file_name(examples_folder(file_name)?);
    // Nothing inside a protected location is read without the grant
    // (`spec/environment/baseline.md`, Protected locations).
    if !reach.may_read(&folder) {
        return None;
    }
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    collect_files(&folder, &folder, &mut files);
    if files.is_empty() {
        return None;
    }
    files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut input = Vec::new();
    for (path, bytes) in files {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
        input.extend_from_slice(bytes.len().to_string().as_bytes());
        input.push(0);
        input.extend_from_slice(&bytes);
    }
    Some(digests::sha256_hex(&input))
}

fn collect_files(folder: &Path, dir: &Path, files: &mut Vec<(String, Vec<u8>)>) {
    let Ok(children) = fs::read_dir(dir) else {
        return;
    };
    for child in children.flatten() {
        let path = child.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_files(folder, &path, files);
        } else if meta.is_file()
            && let Ok(relative) = path.strip_prefix(folder)
            && let Ok(bytes) = fs::read(&path)
        {
            let relative = relative
                .components()
                .map(|component| component.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            files.push((relative, bytes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry_at(absolute: PathBuf) -> Entry {
        Entry {
            root: Root {
                root_id: "root_00000000000000000000000000".to_owned(),
                name: "r".to_owned(),
                path: absolute.parent().map(Path::to_path_buf).unwrap_or_default(),
            },
            path: absolute
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            absolute,
            state: CatalogueState::Valid,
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

    /// Of a root of many entries with one changed, only that entry's row and the row of a path
    /// the store never held are written; when each was observed is not a change.
    #[test]
    fn only_rows_that_changed_are_written() {
        let entries: Vec<Entry> = (0..50)
            .map(|index| entry_at(PathBuf::from(format!("/r/c{index:02}.md"))))
            .collect();
        let stored: Vec<CatalogueRow> = entries
            .iter()
            .map(|entry| row_from_entry(entry, 1_000))
            .collect();
        let mut entries = entries;
        entries[7].title = Some("Edited".to_owned());
        entries.push(entry_at(PathBuf::from("/r/new.md")));
        let root = entries[0].root.clone();
        let reconciled = Reconciled {
            catalogue: Catalogue {
                roots: vec![overcoil_catalogue::RootStatus {
                    root: root.clone(),
                    availability: Availability::Available,
                    truncated: false,
                }],
                entries,
            },
            changes: Vec::new(),
            retired: Vec::new(),
            revisions: Vec::new(),
        };
        let stored: BTreeMap<(&str, &str), &CatalogueRow> = stored
            .iter()
            .map(|row| ((row.root_id.as_str(), row.path.as_str()), row))
            .collect();
        let written: Vec<String> = changed_rows(&reconciled, &stored, &root.root_id, 2_000)
            .into_iter()
            .map(|row| row.path)
            .collect();
        assert_eq!(written, ["c07.md", "new.md"]);
        assert!(changed_rows(&reconciled, &stored, "root_other", 2_000).is_empty());
    }

    #[test]
    fn the_examples_revision_hashes_paths_lengths_and_bytes_in_path_order() {
        let dir = std::env::temp_dir().join(format!("overcoil-examples-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let case = dir.join("log-report.examples").join("case");
        fs::create_dir_all(case.join("input")).unwrap();
        let entry = entry_at(dir.join("log-report.md"));
        assert_eq!(
            examples_revision(&entry, &Reach::Everywhere),
            None,
            "no regular file, no revision"
        );
        fs::write(case.join("example.json"), b"{}").unwrap();
        fs::write(case.join("input").join("app.log"), b"line\n").unwrap();
        let expected =
            digests::sha256_hex(b"case/example.json\x002\x00{}case/input/app.log\x005\x00line\n");
        assert_eq!(
            examples_revision(&entry, &Reach::Everywhere),
            Some(expected)
        );
        // Without the grant, an examples folder in a protected location is never read: this
        // directory is the home folder, whose Documents holds a copy of the command.
        let documents = dir.join("Documents");
        fs::create_dir_all(documents.join("log-report.examples/case")).unwrap();
        fs::write(
            documents.join("log-report.examples/case/example.json"),
            b"{}",
        )
        .unwrap();
        let protected = entry_at(documents.join("log-report.md"));
        let unprotected = Reach::unprotected(&fs::canonicalize(&dir).unwrap());
        assert_eq!(
            examples_revision(
                &entry_at(fs::canonicalize(&documents).unwrap().join("log-report.md")),
                &unprotected
            ),
            None
        );
        assert!(examples_revision(&protected, &Reach::Everywhere).is_some());
        let refused = crate::examples::readable(
            &entry_at(fs::canonicalize(&documents).unwrap().join("log-report.md")),
            &unprotected,
        )
        .unwrap_err();
        assert_eq!(refused.code, "command_unavailable");
        assert_eq!(refused.details["reason"], "full_disk_access");
        assert!(crate::examples::readable(&entry, &unprotected).is_ok());
        assert!(
            crate::examples::examples_dir(
                &entry_at(fs::canonicalize(&documents).unwrap().join("log-report.md")),
                &unprotected
            )
            .is_none()
        );
        assert_eq!(
            examples_revision(&entry_at(dir.join("other.md")), &Reach::Everywhere),
            None
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_root_is_withheld_for_the_grant_or_an_unmounted_volume_before_it_is_read() {
        let base = std::env::temp_dir().join(format!("oc-cat-withheld-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("Documents/cmds")).unwrap();
        fs::create_dir_all(base.join("work")).unwrap();
        let home = fs::canonicalize(&base).unwrap();
        let root = |path: PathBuf| Root {
            root_id: "root_00000000000000000000000000".to_owned(),
            name: "r".to_owned(),
            path,
        };
        let unprotected = Reach::unprotected(&home);
        let documents = root(home.join("Documents/cmds"));
        let work = root(home.join("work"));
        let volume = root(PathBuf::from(format!(
            "/Volumes/OvercoilTestNoSuchVolume{}/cmds",
            std::process::id()
        )));
        assert_eq!(
            withheld(&documents, &unprotected),
            Some(UnavailableReason::FullDiskAccess)
        );
        assert_eq!(withheld(&documents, &Reach::Everywhere), None);
        assert_eq!(withheld(&work, &unprotected), None);
        assert_eq!(
            withheld(&volume, &unprotected),
            Some(UnavailableReason::FullDiskAccess)
        );
        // With the grant, an ejected drive's root is offline, never missing.
        assert_eq!(
            withheld(&volume, &Reach::Everywhere),
            Some(UnavailableReason::Offline)
        );
        assert_eq!(
            root_availability(&volume, &Reach::Everywhere),
            Availability::Unavailable(UnavailableReason::Offline)
        );
        assert_eq!(
            root_availability(&work, &unprotected),
            Availability::Available
        );
        fs::remove_dir_all(&base).unwrap();
    }
}
