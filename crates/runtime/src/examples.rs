//! Saved example cases (`spec/results/examples.md`): the case folders beside a command file,
//! read for `example.list` and verification, and written whole or removed through
//! `example.put` and `example.remove`.
//!
//! A write is a managed write of a folder rather than a file: the runtime checks the root and
//! the expected examples revision, builds the new case in a staging folder inside the examples
//! folder, and swaps it into place, holding [`Shared::writer`] throughout so writes are
//! serialized and no reader that takes the same lock sees a staging folder. A staging folder a
//! killed write leaves behind is removed at the next start ([`remove_leftover_staging`]).
//! Nothing here reads or writes the chain: saving an example approves nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_catalogue::{
    Availability, Catalogue, Composition, Entry, Root, ScanOptions, availability,
};
use overcoil_engine::diagnostic::ResultsDiagnostic;
use overcoil_engine::example::{
    self, CASE_FILE, CaseCommand, CaseContext, CaseReading, ChildOutputs, Declarations,
    MAX_EXAMPLE_BYTES, StubChild, VerifierDeclarations, holds_on_disk, is_case_name, is_real_dir,
    is_real_file,
};
use overcoil_engine::locations::Reach;
use overcoil_format::v2::{self, Kind};
use overcoil_format::{Document, PathKind, examples_folder};
use overcoil_protocol::envelope::{Diagnostic as WireDiagnostic, Encoding, ProtocolError, Request};
use overcoil_protocol::ops::{
    ExampleCase, ExampleFile, ExampleListParams, ExampleListResult, ExamplePutParams,
    ExamplePutResult, ExampleRemoveParams, ExampleRemoveResult, ExampleVerification,
    VerificationStatus,
};
use overcoil_store::runs::Request as Submission;

use crate::base64;
use crate::catalogue::examples_revision;
use crate::digests;
use crate::error;
use crate::ops::{
    Answer, Caller, answer, availability as command_availability, encoded, internal, parse_params,
    resolve_identified, to_map,
};
use crate::platform;
use crate::proposals::{check_revision, writable};
use crate::server::Shared;

/// The longest path of a file in a case, in characters.
const MAX_CASE_PATH: usize = 1024;

/// The suffix of a staging folder's name: `.<case>.<random>.overcoil-case`.
const STAGING_SUFFIX: &str = ".overcoil-case";

/// The examples folder beside a command file, or none when `reach` may not read it: nothing
/// inside a protected location is read without the grant (`spec/environment/baseline.md`,
/// Protected locations).
pub fn examples_dir(entry: &Entry, reach: &Reach) -> Option<PathBuf> {
    let file_name = entry.absolute.file_name()?.to_str()?;
    let folder = entry.absolute.with_file_name(examples_folder(file_name)?);
    reach.may_read(&folder).then_some(folder)
}

/// Refuses a command whose file is in a protected location the runtime may not read now, with
/// `command_unavailable` and reason `full_disk_access`, before its examples are looked at.
pub(crate) fn readable(entry: &Entry, reach: &Reach) -> Result<(), Box<ProtocolError>> {
    if reach.may_read(&entry.absolute) {
        return Ok(());
    }
    Err(crate::error::error(
        "command_unavailable",
        "The command file is in a protected location Overcoil reads only with Full Disk Access.",
        None,
        serde_json::json!({"reason": "full_disk_access"}),
    ))
}

/// The cases of an examples folder, by name: each immediate subdirectory with a case name that
/// holds a regular `example.json`. Symbolic links are not followed.
pub fn cases(folder: &Path) -> Vec<(String, PathBuf)> {
    let Ok(children) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<(String, PathBuf)> = children
        .flatten()
        .filter_map(|child| {
            let name = child.file_name().to_str()?.to_owned();
            let path = child.path();
            (is_case_name(&name) && is_real_dir(&path) && is_real_file(&path.join(CASE_FILE)))
                .then_some((name, path))
        })
        .collect();
    found.sort();
    found
}

/// Every regular file below a case folder, by its path relative to the folder, in byte order
/// of those paths. Symbolic links are neither followed nor listed.
pub fn case_files(case: &Path) -> Vec<(String, PathBuf)> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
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
                walk(base, &path, out);
            } else if meta.is_file()
                && let Ok(relative) = path.strip_prefix(base)
            {
                let relative = relative
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((relative, path));
            }
        }
    }
    let mut out = Vec::new();
    walk(case, case, &mut out);
    out.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    out
}

/// What the command with this ID declares, as a case's verifier is judged by it, when one valid
/// file holds it: a version 1 command's parameters, or a version 2 file.
fn declarations_of(catalogue: &Catalogue, command_id: &str) -> Option<VerifierDeclarations> {
    match catalogue.by_id(command_id).as_slice() {
        [entry] => match (&entry.command, &entry.version_2) {
            (Some(command), _) => Some(VerifierDeclarations::Version1(
                command.frontmatter.params.clone().unwrap_or_default(),
            )),
            (None, Some(command)) => Some(VerifierDeclarations::Version2(command.clone())),
            (None, None) => None,
        },
        _ => None,
    }
}

/// What the child a flow names by ID declares, as a flow case's stubs are checked against it: a
/// work command's or a service's `outputs`, a service's `ready`, a sub-flow's outputs type. None
/// when no one valid file holds it.
fn stub_child(composition: &Composition, id: &str) -> Option<StubChild> {
    let member = composition.resolve(id)?;
    Some(match &member.document {
        Document::V1(_) => StubChild {
            outputs: ChildOutputs::None,
            ready: None,
        },
        Document::V2(command) if command.kind == Kind::Flow => StubChild {
            outputs: flow_outputs(composition, id),
            ready: None,
        },
        Document::V2(command) => StubChild {
            outputs: command
                .frontmatter
                .outputs
                .clone()
                .map_or(ChildOutputs::None, ChildOutputs::Schema),
            ready: command.frontmatter.ready.clone(),
        },
    })
}

/// A sub-flow's outputs type, as a stub of its run is checked against it: unknown when composition
/// built none, for an ID no valid flow holds or a flow with a composition error.
fn flow_outputs(composition: &Composition, id: &str) -> ChildOutputs {
    match composition.flow_outputs(id) {
        Some(Some(schema)) => ChildOutputs::Schema(schema),
        Some(None) => ChildOutputs::None,
        None => ChildOutputs::Unknown,
    }
}

/// The outputs type of each sub-flow `flow`'s `flow` steps name, by command ID, as the Stubs
/// stage checks a case's stubs against it, so a flow case plays them against what its stubs were
/// checked against. Empty for a flow whose steps name none, and for one the coordinator doesn't
/// run.
pub(crate) fn sub_flow_outputs(
    catalogue: &Catalogue,
    flow: &v2::Command,
) -> BTreeMap<String, ChildOutputs> {
    let Ok(plan) = crate::flows::plan::plan(flow) else {
        return BTreeMap::new();
    };
    let mut children = plan
        .steps
        .iter()
        .filter(|step| step.sub_flow)
        .map(|step| step.child.as_str())
        .peekable();
    if children.peek().is_none() {
        return BTreeMap::new();
    }
    let composition = Composition::from_catalogue(catalogue);
    children
        .map(|id| (id.to_owned(), flow_outputs(&composition, id)))
        .collect()
}

/// Reads one case's `example.json` with every stage, against the command and the files `holds`
/// answers for.
fn read_with(
    catalogue: &Catalogue,
    entry: &Entry,
    bytes: &[u8],
    holds: &dyn Fn(&str, Option<PathKind>) -> bool,
) -> CaseReading {
    let params = entry
        .command
        .as_ref()
        .and_then(|command| command.frontmatter.params.clone())
        .unwrap_or_default();
    let declarations = match entry.version_2.as_deref() {
        Some(command) => Declarations::Version2(command),
        None => Declarations::Version1(&params),
    };
    let verifier = |id: &str| declarations_of(catalogue, id);
    // Only a flow's case reads its children, so only then is the catalogue composed.
    let composition = entry.flow().map(|_| Composition::from_catalogue(catalogue));
    let child = |id: &str| {
        composition
            .as_ref()
            .and_then(|composition| stub_child(composition, id))
    };
    example::read(
        bytes,
        &CaseContext {
            command: CaseCommand {
                command_id: entry.id.as_deref().unwrap_or_default(),
                declarations,
            },
            holds,
            verifier: &verifier,
            child: &child,
        },
    )
}

/// Reads a case folder on disk with every stage. An `example.json` past the size limit is read
/// only as far as one byte past it.
pub fn read_case(catalogue: &Catalogue, entry: &Entry, case: &Path) -> CaseReading {
    let bytes = read_bounded(&case.join(CASE_FILE), MAX_EXAMPLE_BYTES + 1).unwrap_or_default();
    read_with(catalogue, entry, &bytes, &|relative, kind| {
        holds_on_disk(case, relative, kind)
    })
}

/// A regular file's bytes, opened without following a link, at most `limit` of them.
fn read_bounded(path: &Path, limit: usize) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let file = platform::open_no_follow(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit as u64).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// The results diagnostics as the protocol carries them, each naming its member of
/// `example.json`.
pub fn wire(diagnostics: &[ResultsDiagnostic]) -> Vec<WireDiagnostic> {
    diagnostics
        .iter()
        .map(|d| WireDiagnostic {
            code: d.code.as_str().to_owned(),
            severity: d.severity.into(),
            message: d
                .message
                .clone()
                .unwrap_or_else(|| d.code.message().to_owned()),
            field: d.field.clone(),
            spans: Vec::new(),
        })
        .collect()
}

fn invalid_params(message: &str, field: &str) -> Box<ProtocolError> {
    error::error("invalid_params", message, Some(field), json!({}))
}

fn check_case_name(case: &str) -> Result<(), Box<ProtocolError>> {
    if is_case_name(case) {
        Ok(())
    } else {
        Err(invalid_params(
            "A case name is 1 to 64 lowercase letters, digits and hyphens, not starting with a hyphen.",
            "/params/case",
        ))
    }
}

fn not_found_case() -> Box<ProtocolError> {
    error::error(
        "not_found",
        "The command has no saved example case with that name.",
        Some("/params/case"),
        json!({"resource": "example"}),
    )
}

fn revision_conflict(current: Option<String>) -> Box<ProtocolError> {
    error::error(
        "revision_conflict",
        "The saved examples changed since the revision this request expects.",
        Some("/params/expected_examples_revision"),
        json!({"current_revision": current}),
    )
}

fn outside_root() -> Box<ProtocolError> {
    error::error(
        "path_outside_root",
        "The examples folder is reached through a symbolic link or isn\u{2019}t a folder.",
        None,
        json!({}),
    )
}

/// The command a write names: one present file, in a root the principal may write.
fn written_entry<'a>(
    catalogue: &'a Catalogue,
    caller: &Caller,
    reference: &str,
    reach: &Reach,
) -> Result<&'a Entry, Box<ProtocolError>> {
    let (entry, conflict) = resolve_identified(caller, catalogue, reference)?;
    if conflict.len() > 1 {
        return Err(crate::ops::identity_conflict(&conflict));
    }
    command_availability(catalogue, entry, &conflict)?;
    readable(entry, reach)?;
    writable(caller, &entry.root)?;
    Ok(entry)
}

/// Every directory from the root down to `dir` is a real directory, reached without a link.
fn contained(root: &Root, dir: &Path) -> Result<(), Box<ProtocolError>> {
    if availability(root) != Availability::Available {
        return Err(outside_root());
    }
    let relative = dir.strip_prefix(&root.path).map_err(|_| outside_root())?;
    let mut at = root.path.clone();
    if !is_real_dir(&at) {
        return Err(outside_root());
    }
    for component in relative.components() {
        at.push(component);
        if fs::symlink_metadata(&at).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(outside_root());
        }
        if at.exists() && !is_real_dir(&at) {
            return Err(outside_root());
        }
    }
    Ok(())
}

/// A decoded file of an `example.put`.
struct CaseFile {
    path: String,
    bytes: Vec<u8>,
}

/// The files a put carries: each path a relative path with no empty, `.` or `..` segment, no
/// two the same and none a folder of another, and at most 1 MiB decoded in all.
fn decode_files(params: &ExamplePutParams) -> Result<Vec<CaseFile>, Box<ProtocolError>> {
    let mut files = Vec::with_capacity(params.files.len());
    let mut total = 0usize;
    for (index, file) in params.files.iter().enumerate() {
        let field = format!("/params/files/{index}/path");
        let segments_ok = file
            .path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
        if file.path.is_empty()
            || file.path.chars().count() > MAX_CASE_PATH
            || file.path.contains('\0')
            || !segments_ok
        {
            return Err(invalid_params(
                "A case file\u{2019}s path is relative to the case folder, with no empty, . or .. segment.",
                &field,
            ));
        }
        let bytes = match file.encoding {
            Encoding::Utf8 => file.content.clone().into_bytes(),
            Encoding::Base64 => base64::decode_standard(&file.content).ok_or_else(|| {
                invalid_params(
                    "The content isn\u{2019}t base64.",
                    &format!("/params/files/{index}/content"),
                )
            })?,
        };
        total += bytes.len();
        if total > MAX_EXAMPLE_BYTES {
            return Err(error::error(
                "too_large",
                "A case is at most 1 MiB decoded.",
                Some("/params/files"),
                json!({"limit": MAX_EXAMPLE_BYTES, "unit": "bytes"}),
            ));
        }
        files.push(CaseFile {
            path: file.path.clone(),
            bytes,
        });
    }
    let paths: BTreeSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    if paths.len() != files.len() {
        return Err(invalid_params(
            "Two files of the case have the same path.",
            "/params/files",
        ));
    }
    for path in &paths {
        if paths
            .iter()
            .any(|other| other.starts_with(&format!("{path}/")))
        {
            return Err(invalid_params(
                "A case file\u{2019}s path is also a folder of another file.",
                "/params/files",
            ));
        }
    }
    if !paths.contains(CASE_FILE) {
        return Err(invalid_params(
            "A case holds example.json.",
            "/params/files",
        ));
    }
    Ok(files)
}

fn staging_name(case: &str) -> Result<String, Box<ProtocolError>> {
    let mut random = [0u8; 8];
    platform::random_bytes(&mut random).map_err(|e| internal(e.to_string()))?;
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(".{case}.{suffix}{STAGING_SUFFIX}"))
}

/// Whether a name is one [`staging_name`] makes.
pub fn is_staging_name(name: &str) -> bool {
    let Some(inner) = name
        .strip_prefix('.')
        .and_then(|rest| rest.strip_suffix(STAGING_SUFFIX))
    else {
        return false;
    };
    let Some((case, random)) = inner.rsplit_once('.') else {
        return false;
    };
    is_case_name(case)
        && random.len() == 16
        && random
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Removes the staging folders killed example writes left in the examples folders of the
/// available roots, at startup. Only a real directory whose name [`is_staging_name`] accepts is
/// removed, and nothing inside it is followed.
pub fn remove_leftover_staging(roots: &[Root], reach: &Reach) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for root in roots {
        if crate::catalogue::root_availability(root, reach) != Availability::Available
            || !is_real_dir(&root.path)
        {
            continue;
        }
        for dir in overcoil_catalogue::directories(&root.path, &ScanOptions::new()) {
            let Ok(children) = fs::read_dir(&dir) else {
                continue;
            };
            for child in children.flatten() {
                let is_examples = child
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.ends_with(".examples"));
                if !is_examples || !is_real_dir(&child.path()) {
                    continue;
                }
                let Ok(inside) = fs::read_dir(child.path()) else {
                    continue;
                };
                for staged in inside.flatten() {
                    let path = staged.path();
                    if staged.file_name().to_str().is_some_and(is_staging_name)
                        && is_real_dir(&path)
                        && fs::remove_dir_all(&path).is_ok()
                    {
                        removed.push(path);
                    }
                }
            }
        }
    }
    removed
}

/// Writes a case's files into a new staging folder, creating directories as their paths need.
fn stage(dir: &Path, files: &[CaseFile]) -> std::io::Result<()> {
    fs::create_dir(dir)?;
    for file in files {
        let path = file
            .path
            .split('/')
            .fold(dir.to_path_buf(), |path, segment| path.join(segment));
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut handle = fs::File::options()
            .write(true)
            .create_new(true)
            .open(&path)?;
        handle.write_all(&file.bytes)?;
        handle.sync_all()?;
    }
    Ok(())
}

/// A deduplicated operation's earlier submission: its result replayed, or a conflict.
async fn replay(
    shared: &Arc<Shared>,
    caller: &Caller,
    request: &Request,
    request_id: &str,
    digest: &str,
) -> Result<Option<Map<String, Value>>, Box<ProtocolError>> {
    let lookup = (caller.principal.principal_id.clone(), request_id.to_owned());
    let earlier = shared
        .with_store(move |store| store.earlier_submission(&lookup.0, &lookup.1))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let Some(earlier) = earlier else {
        return Ok(None);
    };
    match earlier.result_json {
        Some(result) if earlier.op == request.op && earlier.params_digest == digest => {
            serde_json::from_str(&result)
                .map(Some)
                .map_err(|e| internal(format!("the recorded result: {e}")))
        }
        _ => Err(error::error(
            "request_id_conflict",
            "This request ID was used with different parameters.",
            Some("/request_id"),
            json!({"op": earlier.op}),
        )),
    }
}

async fn record(
    shared: &Arc<Shared>,
    caller: &Caller,
    request: &Request,
    request_id: &str,
    digest: &str,
    result: &Map<String, Value>,
) -> Result<(), Box<ProtocolError>> {
    let submission = Submission {
        principal_id: caller.principal.principal_id.clone(),
        request_id: request_id.to_owned(),
        op: request.op.clone(),
        params_digest: digest.to_owned(),
        submitted_at: shared.now_ms(),
    };
    let result_json = Value::Object(result.clone()).to_string();
    shared
        .with_store(move |store| store.record_submission(&submission, &result_json))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))
}

/// Runs a deduplicated example write under the writer lock.
pub(crate) async fn deduplicated<F, Fut>(
    shared: &Arc<Shared>,
    caller: &Caller,
    request: &Request,
    write: F,
) -> Answer
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Map<String, Value>, Box<ProtocolError>>>,
{
    let Some(request_id) = request.request_id.clone() else {
        return answer(Err(error::error(
            "invalid_envelope",
            format!("{} carries a request_id.", request.op),
            Some("/request_id"),
            json!({}),
        )));
    };
    let mut out = Answer {
        result: Err(error::simple("internal_error", "unset")),
        request_id: Some(request_id.clone()),
        deduplicated: Some(false),
    };
    let _writer = shared.writer.lock().await;
    let digest = digests::sha256_hex(Value::Object(request.params.clone()).to_string().as_bytes());
    out.result = match replay(shared, caller, request, &request_id, &digest).await {
        Ok(Some(result)) => {
            out.deduplicated = Some(true);
            Ok(result)
        }
        Ok(None) => match write().await {
            Ok(result) => record(shared, caller, request, &request_id, &digest, &result)
                .await
                .map(|()| result),
            Err(refusal) => Err(refusal),
        },
        Err(refusal) => Err(refusal),
    };
    out
}

/// `example.put`: one case folder written whole.
pub async fn example_put(shared: &Arc<Shared>, caller: &Caller, request: &Request) -> Answer {
    deduplicated(shared, caller, request, || {
        put(shared, caller, &request.params)
    })
    .await
}

async fn put(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: ExamplePutParams = parse_params(params)?;
    check_case_name(&params.case)?;
    if let Some(expected) = &params.expected_examples_revision {
        check_revision(expected, "/params/expected_examples_revision")?;
    }
    let catalogue = shared.catalogue();
    // One Full Disk Access check for the whole operation: nothing inside a protected location
    // is read without the grant.
    let reach = shared.reach();
    let entry = written_entry(&catalogue, caller, &params.command, &reach)?;
    crate::ops::refuse_service(entry)?;
    let files = decode_files(&params)?;
    let case_bytes = files
        .iter()
        .find(|file| file.path == CASE_FILE)
        .map(|file| file.bytes.clone())
        .unwrap_or_default();
    let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    let holds = |relative: &str, kind: Option<PathKind>| {
        let file = paths.contains(&relative);
        let directory = relative.is_empty()
            || paths
                .iter()
                .any(|path| path.starts_with(&format!("{relative}/")));
        match kind {
            Some(PathKind::File) => file,
            Some(PathKind::Directory) => directory,
            _ => file || directory,
        }
    };
    let reading = read_with(&catalogue, entry, &case_bytes, &holds);
    if !reading.is_valid() {
        let mut refusal = error::error(
            "validation_failed",
            "The case\u{2019}s example.json isn\u{2019}t valid; nothing was written.",
            Some("/params/files"),
            json!({}),
        );
        refusal.diagnostics = wire(&reading.diagnostics);
        return Err(refusal);
    }
    let previous = examples_revision(entry, &reach);
    if previous != params.expected_examples_revision {
        return Err(revision_conflict(previous));
    }
    let folder = examples_dir(entry, &reach).ok_or_else(outside_root)?;
    let command_dir = folder.parent().ok_or_else(outside_root)?.to_path_buf();
    contained(&entry.root, &command_dir)?;
    if folder.exists() && !is_real_dir(&folder) {
        return Err(outside_root());
    }
    let case_dir = folder.join(&params.case);
    if fs::symlink_metadata(&case_dir).is_ok() && !is_real_dir(&case_dir) {
        return Err(outside_root());
    }
    let staging = folder.join(staging_name(&params.case)?);
    let old = folder.join(staging_name(&params.case)?);
    let written = (|| {
        if !folder.exists() {
            fs::create_dir(&folder)?;
        }
        if let Err(error) = stage(&staging, &files) {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
        // Swapped in two renames: the case that was there steps aside, the new one takes its
        // name, and only then is the old one removed.
        let replaced = is_real_dir(&case_dir);
        if replaced {
            fs::rename(&case_dir, &old)?;
        }
        if let Err(error) = fs::rename(&staging, &case_dir) {
            if replaced {
                let _ = fs::rename(&old, &case_dir);
            }
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
        if replaced {
            fs::remove_dir_all(&old)?;
        }
        Ok(())
    })();
    written.map_err(|e| internal(format!("writing the case: {e}")))?;
    let current = examples_revision(entry, &reach)
        .ok_or_else(|| internal("the written case left no examples revision".to_owned()))?;
    to_map(&ExamplePutResult {
        command_id: entry.id.clone().unwrap_or_default(),
        case: params.case,
        examples_revision: current,
        previous_examples_revision: previous,
    })
}

/// `example.remove`: one case folder removed.
pub async fn example_remove(shared: &Arc<Shared>, caller: &Caller, request: &Request) -> Answer {
    deduplicated(shared, caller, request, || {
        remove(shared, caller, &request.params)
    })
    .await
}

async fn remove(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: ExampleRemoveParams = parse_params(params)?;
    check_case_name(&params.case)?;
    check_revision(
        &params.expected_examples_revision,
        "/params/expected_examples_revision",
    )?;
    let catalogue = shared.catalogue();
    // One Full Disk Access check for the whole operation: nothing inside a protected location
    // is read without the grant.
    let reach = shared.reach();
    let entry = written_entry(&catalogue, caller, &params.command, &reach)?;
    let folder = examples_dir(entry, &reach).ok_or_else(not_found_case)?;
    let case_dir = folder.join(&params.case);
    if !cases(&folder).iter().any(|(name, _)| *name == params.case) {
        return Err(not_found_case());
    }
    let current = examples_revision(entry, &reach);
    if current.as_deref() != Some(params.expected_examples_revision.as_str()) {
        return Err(revision_conflict(current));
    }
    contained(&entry.root, &folder)?;
    let aside = folder.join(staging_name(&params.case)?);
    fs::rename(&case_dir, &aside)
        .and_then(|()| fs::remove_dir_all(&aside))
        .map_err(|e| internal(format!("removing the case: {e}")))?;
    to_map(&ExampleRemoveResult {
        command_id: entry.id.clone().unwrap_or_default(),
        case: params.case,
        examples_revision: examples_revision(entry, &reach),
    })
}

/// A case's name and, when asked for, its files by relative path with their bytes.
type ListedCase = (String, Vec<(String, Vec<u8>)>);

/// `example.list`: a command's cases, with their files when asked, and what the verifications
/// the runtime holds say about each executable digest and examples revision.
pub async fn example_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(list(shared, caller, params).await)
}

async fn list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: ExampleListParams = parse_params(params)?;
    let catalogue = shared.catalogue();
    // One Full Disk Access check for the whole operation: nothing inside a protected location
    // is read without the grant.
    let reach = shared.reach();
    let (entry, _) = resolve_identified(caller, &catalogue, &params.command)?;
    readable(entry, &reach)?;
    let command_id = entry.id.clone().unwrap_or_default();
    // Read under the writer lock, so a write's staging folder is never part of what is listed.
    let (revision, found) = {
        let _writer = shared.writer.lock().await;
        let found = examples_dir(entry, &reach)
            .map(|folder| cases(&folder))
            .unwrap_or_default();
        let files: Vec<ListedCase> = if params.include_content == Some(true) {
            let mut total = 0usize;
            let mut out = Vec::new();
            for (name, path) in &found {
                let mut files = Vec::new();
                for (relative, file) in case_files(path) {
                    let bytes = read_bounded(&file, MAX_EXAMPLE_BYTES + 1).unwrap_or_default();
                    total += bytes.len();
                    if total > MAX_EXAMPLE_BYTES {
                        return Err(error::error(
                            "too_large",
                            "The cases\u{2019} files are more than 1 MiB; list them without content.",
                            Some("/params/include_content"),
                            json!({"limit": MAX_EXAMPLE_BYTES, "unit": "bytes"}),
                        ));
                    }
                    files.push((relative, bytes));
                }
                out.push((name.clone(), files));
            }
            out
        } else {
            found
                .iter()
                .map(|(name, _)| (name.clone(), Vec::new()))
                .collect()
        };
        (examples_revision(entry, &reach), files)
    };
    let cases: Vec<ExampleCase> = found
        .into_iter()
        .map(|(name, files)| ExampleCase {
            name,
            files: (params.include_content == Some(true)).then(|| {
                files
                    .into_iter()
                    .map(|(path, bytes)| {
                        let size = bytes.len() as u64;
                        let (encoding, content) = encoded(bytes);
                        ExampleFile {
                            path,
                            size,
                            encoding,
                            content,
                        }
                    })
                    .collect()
            }),
        })
        .collect();
    let verification =
        crate::verification::statuses(shared, &catalogue, entry, revision.as_deref()).await?;
    to_map(&ExampleListResult {
        command_id,
        examples_revision: revision,
        cases,
        verification,
    })
}

/// A status for the list: passed or failed for a record that says so, unverified otherwise.
pub(crate) fn status_of(state: &str) -> VerificationStatus {
    match state {
        "passed" => VerificationStatus::Passed,
        "failed" => VerificationStatus::Failed,
        _ => VerificationStatus::Unverified,
    }
}

/// One line of the list's verification status.
pub(crate) fn line(
    executable_digest: &str,
    examples_revision: &str,
    status: VerificationStatus,
    verification_id: Option<String>,
) -> ExampleVerification {
    ExampleVerification {
        executable_digest: executable_digest.to_owned(),
        examples_revision: examples_revision.to_owned(),
        status,
        verification_id,
    }
}
