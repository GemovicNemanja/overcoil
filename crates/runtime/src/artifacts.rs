//! A run's artifacts: admitting what the run left in its artifact directory at the finish
//! (`spec/results/run-directories.md`, Admitting artifacts), reclaiming expired artifacts first
//! through the retention transaction (`spec/storage/transactions.md`, retention), and serving
//! `artifact.list` and `artifact.read` (`spec/protocol/operations.md`).
//!
//! Every file-system step here stays inside `<support>/runs`, never follows a symbolic link and
//! never follows a path a command supplied (`ARCHITECTURE.md` §7.2): a link is removed as a link, and a
//! read reaches a file only through real directories.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_engine::artifacts::{self, Bounds, Decision, Entry};
use overcoil_engine::diagnostic::ResultsDiagnostic;
use overcoil_protocol::envelope::{Encoding, ProtocolError};
use overcoil_protocol::ops::{
    ArtifactEntry, ArtifactListParams, ArtifactReadParams, ArtifactReadResult,
    ArtifactRemovalReason, OperationName,
};
use overcoil_store::artifacts::{ArtifactLimits, ArtifactRecord, MarkedArtifact, RetentionPoint};
use overcoil_store::chain::StoreError;
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;
use overcoil_store::runs::AdmittedArtifact;

use crate::base64;
use crate::error;
use crate::ops::{
    Answer, Caller, Paging, answer, internal, parse_params, reached_run, served, to_map,
};
use crate::server::Shared;

/// The largest range one `artifact.read` returns, as the schema bounds `length`.
pub(crate) const MAX_READ: u64 = 1_048_576;

/// What admission decided for one run, as the finish transaction records it and the directory
/// is then brought to match.
#[derive(Debug, Clone, Default)]
pub struct Admitted {
    /// The rows the finish transaction writes.
    pub rows: Vec<AdmittedArtifact>,
    /// The diagnostics that travel with the result file's.
    pub diagnostics: Vec<ResultsDiagnostic>,
    /// The paths kept on disk: every admitted path, or none when the command keeps metadata only.
    pub kept: BTreeSet<String>,
}

/// Decides a run's artifacts from a walk taken after its process group was reaped: the limits
/// in force for the command, the bytes every other run keeps, and the walk's entries. A run of a
/// command that kept metadata only when it started is decided with no budget to spend, so its
/// rows say what the run produced, and nothing is kept on disk.
pub fn admit(
    store: &Store,
    command_id: &str,
    metadata_only: bool,
    entries: Vec<Entry>,
    now_ms: i64,
) -> Result<Admitted, StoreError> {
    let limits = match store.artifact_limits(command_id) {
        Ok(limits) => limits,
        // In lockdown no limit is known: the run's files are kept as long as any value allows,
        // rather than refused or removed by a limit the person may have changed.
        Err(StoreError::Lockdown(_)) => ArtifactLimits::KEEPING,
        Err(other) => return Err(other),
    };
    let decision: Decision = if metadata_only {
        artifacts::decide(entries, u64::MAX, limits.budget_bytes, Bounds::RUNTIME)
    } else {
        let kept = store.kept_artifact_bytes()?;
        artifacts::decide(
            entries,
            limits.budget_bytes.saturating_sub(kept),
            limits.budget_bytes,
            Bounds::RUNTIME,
        )
    };
    let expires_at = now_ms.saturating_add(limits.max_age_ms);
    let rows: Vec<AdmittedArtifact> = decision
        .kept
        .iter()
        .map(|entry| AdmittedArtifact {
            path: entry.path.clone(),
            size_bytes: entry.size,
            media_type: artifacts::media_type(&entry.path).map(str::to_owned),
            admitted_at: now_ms,
            expires_at: Some(expires_at),
        })
        .collect();
    let kept = if metadata_only {
        BTreeSet::new()
    } else {
        rows.iter().map(|row| row.path.clone()).collect()
    };
    Ok(Admitted {
        rows,
        diagnostics: decision.diagnostics,
        kept,
    })
}

/// Walks a run's artifact directory. A walk that fails keeps nothing, which the finish records
/// as a run with no artifacts; the directory is then removed like any other that kept none.
pub fn walk(run_dir: &Path) -> Vec<Entry> {
    artifacts::scan(&run_dir.join("artifacts"), Bounds::RUNTIME).unwrap_or_else(|error| {
        eprintln!(
            "overcoil-runtime: walking {} failed, so nothing in it is kept: {error}",
            run_dir.display()
        );
        Vec::new()
    })
}

/// Brings a finished run's directory in line with what its finish recorded: nothing kept
/// removes the whole directory; otherwise every entry of `artifacts` not kept is removed and
/// everything beside `artifacts` goes. Nothing is followed.
pub fn settle_run_dir(run_dir: &Path, kept: &BTreeSet<String>) {
    if !is_real_dir(run_dir) {
        return;
    }
    if kept.is_empty() {
        if let Err(error) = fs::remove_dir_all(run_dir) {
            eprintln!(
                "overcoil-runtime: removing {} failed: {error}",
                run_dir.display()
            );
        }
        return;
    }
    if let Err(error) = artifacts::remove_unkept(&run_dir.join("artifacts"), kept) {
        eprintln!(
            "overcoil-runtime: removing what {} did not keep failed: {error}",
            run_dir.display()
        );
    }
    trim(run_dir);
}

/// Leaves only `artifacts` in a run directory. A link is removed as a link.
pub fn trim(run_dir: &Path) {
    let Ok(entries) = fs::read_dir(run_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() == "artifacts" && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let path = entry.path();
        let _ = match entry.file_type() {
            Ok(kind) if kind.is_dir() => fs::remove_dir_all(&path),
            _ => fs::remove_file(&path),
        };
    }
}

/// The retention transaction for artifacts whose expiry has passed: the rows are marked removed
/// and committed, then their files are deleted, then a run directory whose artifacts are all
/// removed is deleted (`spec/storage/retention.md`, The job). `crash` is asked at both
/// `retention` points of `spec/storage/crash-points.json`; the runtime passes one that never
/// stops. A file the delete misses is deleted at the next start's reconciliation.
pub fn reclaim(
    store: &mut Store,
    runs: &Path,
    now_ms: i64,
    crash: &mut dyn FnMut(RetentionPoint) -> bool,
) -> Result<Vec<MarkedArtifact>, StoreError> {
    let marked = store.expire_artifacts(now_ms, crash)?;
    delete_marked(store, runs, &marked)?;
    if crash(RetentionPoint::AfterDelete) {
        return Err(StoreError::RetentionCrashed(RetentionPoint::AfterDelete));
    }
    Ok(marked)
}

/// Deletes the files of artifacts a retention commit marked removed, through real directories
/// only, then each run directory whose artifacts are now all removed.
pub fn delete_marked(
    store: &Store,
    runs: &Path,
    marked: &[MarkedArtifact],
) -> Result<(), StoreError> {
    let mut touched = BTreeSet::new();
    for artifact in marked {
        let run_dir = runs.join(&artifact.run_id);
        if let Err(error) = remove_inside(&run_dir, &artifact.path) {
            eprintln!(
                "overcoil-runtime: deleting expired artifact {} of run {} failed: {error}",
                artifact.path, artifact.run_id
            );
        }
        touched.insert(artifact.run_id.clone());
    }
    for run_id in touched {
        let all_removed = store.artifact_rows(&run_id)?.iter().all(|row| row.removed);
        let run_dir = runs.join(&run_id);
        if all_removed
            && is_real_dir(&run_dir)
            && let Err(error) = fs::remove_dir_all(&run_dir)
        {
            eprintln!(
                "overcoil-runtime: removing {} failed: {error}",
                run_dir.display()
            );
        }
    }
    Ok(())
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// The directories from the run directory down to the one holding `name`, each of which must
/// be a real directory for a step to pass through it.
fn chain(run_dir: &Path, name: &str) -> Vec<PathBuf> {
    let mut dirs = vec![run_dir.to_path_buf(), run_dir.join("artifacts")];
    let segments: Vec<&str> = name.split('/').collect();
    let mut dir = run_dir.join("artifacts");
    for segment in &segments[..segments.len().saturating_sub(1)] {
        dir = dir.join(segment);
        dirs.push(dir.clone());
    }
    dirs
}

/// Whether `name` is a path admission could have recorded: `/`-separated segments, none empty,
/// `.` or `..`.
fn well_formed(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('\0')
        && name
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

/// Deletes one artifact's file through real directories only, then each directory above it
/// that it leaves empty, up to `artifacts`.
fn remove_inside(run_dir: &Path, name: &str) -> io::Result<()> {
    if !well_formed(name) || !chain(run_dir, name).iter().all(|dir| is_real_dir(dir)) {
        // Something replaced a directory with a link or a file; reconciliation settles it.
        return Ok(());
    }
    let path = run_dir.join("artifacts").join(name);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_dir() => fs::remove_dir_all(&path)?,
        Ok(_) => fs::remove_file(&path)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let artifacts = run_dir.join("artifacts");
    let mut parent = path.parent().map(Path::to_path_buf);
    while let Some(dir) = parent {
        if dir == artifacts || fs::remove_dir(&dir).is_err() {
            break;
        }
        parent = dir.parent().map(Path::to_path_buf);
    }
    Ok(())
}

/// Opens an admitted artifact's file for reading, re-checking its identity: every directory from
/// the run directory down is a real directory, the file is a regular file opened without
/// following a link, and the path still names the file that was opened. Anything else answers
/// none, so a link or rename made after admission can't redirect the read.
pub(crate) fn open_admitted(run_dir: &Path, name: &str) -> Option<fs::File> {
    let dirs = chain(run_dir, name);
    if !well_formed(name) || !dirs.iter().all(|dir| is_real_dir(dir)) {
        return None;
    }
    let path = run_dir.join("artifacts").join(name);
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .ok()?;
    let opened = file.metadata().ok()?;
    if !opened.file_type().is_file() {
        return None;
    }
    // Checked again after the open, so a directory swapped for a link in between is caught.
    let at_path = fs::symlink_metadata(&path).ok()?;
    let same = at_path.dev() == opened.dev() && at_path.ino() == opened.ino();
    (same && dirs.iter().all(|dir| is_real_dir(dir))).then_some(file)
}

fn removal_reason(reason: Option<&str>) -> Option<ArtifactRemovalReason> {
    match reason? {
        "expired" => Some(ArtifactRemovalReason::Expired),
        "person" => Some(ArtifactRemovalReason::Person),
        "missing" => Some(ArtifactRemovalReason::Missing),
        "metadata_only" => Some(ArtifactRemovalReason::MetadataOnly),
        _ => None,
    }
}

pub(crate) fn entry(record: &ArtifactRecord) -> ArtifactEntry {
    ArtifactEntry {
        name: record.path.clone(),
        size: record.size_bytes,
        media_type: record.media_type.clone(),
        created_at: to_time(record.admitted_at),
        expires_at: record.expires_at.map(to_time),
        removed_at: record.removed_at.map(to_time),
        removal_reason: removal_reason(record.removal_reason.as_deref()),
    }
}

/// `artifact.list`: every artifact the run admitted, in byte order of names, with the ones whose
/// content is gone still listed, and when and why it went.
pub async fn artifact_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: ArtifactListParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let paging = match Paging::read(
        caller,
        "artifact.list",
        &json!({"run_id": params.run_id}),
        params.page.as_ref(),
    ) {
        Ok(paging) => paging,
        Err(e) => return answer(Err(e)),
    };
    let row = match reached_run(shared, caller, params.run_id)
        .await
        .and_then(|(row, reach)| served(OperationName::ArtifactList, reach).map(|()| row))
    {
        Ok(row) => row,
        Err(e) => return answer(Err(e)),
    };
    let run_id = row.run_id.clone();
    let records = match shared
        .with_store(move |store| store.artifacts(&run_id))
        .await
    {
        Ok(Ok(records)) => records,
        Ok(Err(e)) => return answer(Err(internal(e.to_string()))),
        Err(e) => return answer(Err(internal(e))),
    };
    answer(to_map(&paging.take(records.iter().map(entry).collect())))
}

pub(crate) fn artifact_not_found(message: &str) -> Box<ProtocolError> {
    error::error(
        "not_found",
        message,
        Some("/params/name"),
        json!({"resource": "artifact"}),
    )
}

/// `artifact.read`: a byte range of an artifact whose content is kept, never past the size it was
/// admitted with, from the file reached as [`open_admitted`] requires.
pub async fn artifact_read(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: ArtifactReadParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let length = params.length.unwrap_or(MAX_READ);
    if !(1..=MAX_READ).contains(&length) {
        return answer(Err(error::error(
            "invalid_params",
            "The length is between 1 and 1048576.",
            Some("/params/length"),
            json!({}),
        )));
    }
    let offset = params.offset.unwrap_or(0);
    let row = match reached_run(shared, caller, params.run_id)
        .await
        .and_then(|(row, reach)| served(OperationName::ArtifactRead, reach).map(|()| row))
    {
        Ok(row) => row,
        Err(e) => return answer(Err(e)),
    };
    let run_id = row.run_id.clone();
    let name = params.name.clone();
    let record = match shared
        .with_store(move |store| store.artifact(&run_id, &name))
        .await
    {
        Ok(Ok(record)) => record,
        Ok(Err(e)) => return answer(Err(internal(e.to_string()))),
        Err(e) => return answer(Err(internal(e))),
    };
    let Some(record) = record else {
        return answer(Err(artifact_not_found(
            "The run admitted no artifact by that name.",
        )));
    };
    if record.removed_at.is_some() {
        return answer(Err(error::error(
            "payload_expired",
            "This artifact\u{2019}s content is no longer kept; its name, size and dates remain.",
            Some("/params/name"),
            json!({"payload": "artifact"}),
        )));
    }
    let run_dir = shared.paths.run_dir_of(&row.run_id);
    let size = record.size_bytes;
    let read = tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
        let mut file = open_admitted(&run_dir, &record.path)?;
        let wanted = size.saturating_sub(offset).min(length);
        let mut bytes = Vec::new();
        if wanted > 0 {
            file.seek(SeekFrom::Start(offset)).ok()?;
            file.take(wanted).read_to_end(&mut bytes).ok()?;
        }
        Some(bytes)
    })
    .await;
    let bytes = match read {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return answer(Err(artifact_not_found(
                "The artifact\u{2019}s file is no longer the one Overcoil admitted.",
            )));
        }
        Err(e) => return answer(Err(internal(e.to_string()))),
    };
    let wanted = size.saturating_sub(offset).min(length);
    let served = Served::of(bytes, offset, size, wanted);
    answer(to_map(&ArtifactReadResult {
        name: params.name,
        size,
        offset,
        length: served.length,
        encoding: served.encoding,
        data: served.data,
        eof: served.eof,
    }))
}

/// A byte range as `artifact.read` and `state.read` serve it (`spec/protocol/operations.md`):
/// `utf8` text when the bytes are valid UTF-8, a range that would end inside a sequence after
/// valid text cut before it, and `base64` otherwise.
pub(crate) struct Served {
    pub length: u64,
    pub encoding: Encoding,
    pub data: String,
    pub eof: bool,
}

impl Served {
    /// The range of `wanted` bytes read at `offset` of a file of `size` bytes, of which `bytes`
    /// were there.
    pub(crate) fn of(bytes: Vec<u8>, offset: u64, size: u64, wanted: u64) -> Self {
        let read = bytes.len() as u64;
        // The range reached the size, or the file ended before it.
        let eof = offset.saturating_add(read) >= size || read < wanted;
        match String::from_utf8(bytes) {
            Ok(text) => Self {
                length: read,
                encoding: Encoding::Utf8,
                data: text,
                eof,
            },
            Err(error) => {
                let valid = error.utf8_error().valid_up_to();
                let mut bytes = error.into_bytes();
                let cut = std::str::from_utf8(&bytes[valid..])
                    .err()
                    .is_some_and(|rest| rest.error_len().is_none());
                if cut && valid > 0 {
                    bytes.truncate(valid);
                    Self {
                        length: valid as u64,
                        encoding: Encoding::Utf8,
                        data: String::from_utf8(bytes).unwrap_or_default(),
                        eof: false,
                    }
                } else {
                    Self {
                        length: read,
                        encoding: Encoding::Base64,
                        data: base64::encode_standard(&bytes),
                        eof,
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod served_tests {
    use super::*;

    #[test]
    fn text_is_served_as_text_and_other_bytes_in_base64() {
        let text = Served::of(b"# Report\n".to_vec(), 0, 9, 9);
        assert_eq!(text.encoding, Encoding::Utf8);
        assert_eq!(text.data, "# Report\n");
        assert!(text.eof);
        let binary = Served::of(vec![0xff, 0x00], 0, 2, 2);
        assert_eq!(binary.encoding, Encoding::Base64);
        assert_eq!(binary.data, "/wA=");
        assert_eq!(binary.length, 2);
        // A range ending inside a sequence after text ends before it, and isn't the end.
        let e_acute = "caf\u{e9}".as_bytes();
        let cut = Served::of(e_acute[..4].to_vec(), 0, 5, 4);
        assert_eq!(cut.encoding, Encoding::Utf8);
        assert_eq!((cut.data.as_str(), cut.length, cut.eof), ("caf", 3, false));
        // The next range starts with the sequence and reads it whole.
        let rest = Served::of(e_acute[3..].to_vec(), 3, 5, 2);
        assert_eq!(
            (rest.encoding, rest.data.as_str(), rest.eof),
            (Encoding::Utf8, "\u{e9}", true)
        );
        // A file that ends inside a sequence leaves it to base64 rather than an empty range.
        let torn = Served::of(e_acute[3..4].to_vec(), 3, 4, 1);
        assert_eq!(
            (torn.encoding, torn.length, torn.eof),
            (Encoding::Base64, 1, true)
        );
    }
}
