//! `proposal.create`, `proposal.update`, `proposal.adopt` and `proposal.archive`: the
//! operations that write a command file or archive it (`spec/protocol/operations.md`,
//! proposals). Each is a managed write
//! ([`crate::writes`]), deduplicated by request ID, and a proposal: a written file starts, or
//! stays, unapproved until the person approves that exact executable version in the app.
//! Nothing here reads or writes an admission; the review state a result reports is computed
//! from the chain as it already is.
//!
//! Every write holds [`Shared::writer`] from the deduplication check to the swap of the served
//! catalogue, so writes are serialized through the runtime and a retry never races the write
//! it repeats.
//!
//! Content of format version 1 or 2 is judged as the catalogue judges the file it writes: by
//! `parse_document`, and for a flow by its composition against the catalogue with the file in
//! it (`spec/format/composition.md`), so a flow whose child doesn't resolve is refused with a
//! `child_unresolved` diagnostic at the step that names it.

use std::sync::Arc;

use serde::Serialize;
use serde_json::{Map, Value, json};

use overcoil_catalogue::{Catalogue, Entry, Root, ScanOptions, is_scanned, scan};
use overcoil_format::{
    Diagnostic, Document, DocumentCreation, MAX_FILE_SIZE, Severity, has_id, locate,
    parse_document, parse_document_creation,
};
use overcoil_protocol::envelope::{Diagnostic as WireDiagnostic, ProtocolError, Request};
use overcoil_protocol::ops::{
    ProposalAdoptParams, ProposalAdoptResult, ProposalCreateParams, ProposalCreateResult,
    ProposalEdit, ProposalUpdateParams, ProposalUpdateResult, ReviewState, Source, WrittenCommand,
};
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::runs::Request as Submission;
use overcoil_store::writes::WriteRecord;

use crate::catalogue::{composition_diagnostics, row_from_entry};
use crate::chain::ChainView;
use crate::digests;
use crate::error;
use crate::ids;
use crate::ops::{
    self, Answer, Caller, identity_conflict, internal, parse_params, resolve, review, review_facts,
    to_map,
};
use crate::server::Shared;
use crate::spans;
use crate::writes::{self, Expect, Plan, Refusal, Target};

/// The longest `content` the schema admits, in characters.
const MAX_CONTENT_CHARS: usize = 1_048_576;

/// The longest path the schema admits, in characters.
const MAX_PATH_CHARS: usize = 1024;

/// A write the checks have accepted: what to write, the entry the file becomes, and the result.
struct Accepted {
    target: Target,
    expect: Expect,
    bytes: Vec<u8>,
    command_id: String,
    /// The catalogue with the written file in it, its entry at `index`.
    catalogue: Catalogue,
    index: usize,
    result: Map<String, Value>,
}

fn invalid_params(message: &str, field: &str, details: Value) -> Box<ProtocolError> {
    error::error("invalid_params", message, Some(field), details)
}

/// The `relative_path` and `command_path` rules of the schema, plus no empty segment, since
/// the catalogue names a file by its components joined with `/`.
fn check_path(path: &str) -> Result<(), Box<ProtocolError>> {
    let segments_ok = path
        .split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    if path.chars().count() > MAX_PATH_CHARS
        || path.starts_with('/')
        || path.contains('\0')
        || !segments_ok
        || !path.ends_with(".md")
    {
        return Err(invalid_params(
            "The path is a relative path inside the root that names a .md file.",
            "/params/path",
            json!({}),
        ));
    }
    Ok(())
}

/// The schema's `revision` rule.
pub(crate) fn check_revision(revision: &str, field: &str) -> Result<(), Box<ProtocolError>> {
    if revision.is_empty()
        || revision.len() > 128
        || !revision.bytes().all(|b| (b'!'..=b'~').contains(&b))
    {
        return Err(invalid_params(
            "The expected revision is not a revision.",
            field,
            json!({}),
        ));
    }
    Ok(())
}

/// The content's size: the schema's character bound, then the format's byte limit.
fn check_content(content: &str) -> Result<(), Box<ProtocolError>> {
    if content.chars().count() > MAX_CONTENT_CHARS {
        return Err(invalid_params(
            "The content is longer than the operation carries.",
            "/params/content",
            json!({}),
        ));
    }
    if content.len() > MAX_FILE_SIZE {
        return Err(error::error(
            "too_large",
            "A command file is at most 1 MiB.",
            Some("/params/content"),
            json!({"limit": MAX_FILE_SIZE, "unit": "bytes"}),
        ));
    }
    Ok(())
}

pub(crate) fn writable(caller: &Caller, root: &Root) -> Result<(), Box<ProtocolError>> {
    if caller.principal.writable_roots.contains(&root.root_id) {
        return Ok(());
    }
    Err(error::error(
        "root_not_writable",
        format!(
            "{} is not among this client\u{2019}s writable roots.",
            root.name
        ),
        None,
        json!({"root": root.name}),
    ))
}

/// A managed write never creates a file the catalogue would not list, so a path the walk never
/// reads is refused before the file system is touched.
fn check_scanned(root: &Root, path: &str) -> Result<(), Box<ProtocolError>> {
    if is_scanned(&root.path, path, &ScanOptions::new()) {
        return Ok(());
    }
    Err(invalid_params(
        "The catalogue never reads that path: it is too deep, inside a skipped or saved-examples folder, or not a command file name.",
        "/params/path",
        json!({}),
    ))
}

/// Refuses a name another present command in the target's root already uses, as a creation
/// and a rename both must.
fn name_free(
    catalogue: &Catalogue,
    target: &Target,
    name: Option<&str>,
) -> Result<(), Box<ProtocolError>> {
    let Some(name) = name else {
        return Ok(());
    };
    let taken = catalogue.entries.iter().find(|known| {
        known.root.root_id == target.root.root_id
            && known.path != target.path
            && known.is_present()
            && known.name.as_deref() == Some(name)
    });
    match taken {
        None => Ok(()),
        Some(taken) => Err(error::error(
            "already_exists",
            "A command with that name is already in the root; nothing was written.",
            Some("/params/content"),
            json!({"revision": taken.full_file_revision}),
        )),
    }
}

/// The error a refused write answers with. `path_field` names the request member a path
/// problem is about, when the request carries one.
fn refused(refusal: Refusal, path_field: Option<&str>) -> Box<ProtocolError> {
    match refusal {
        Refusal::RootUnavailable(reason) => error::error(
            "command_unavailable",
            "The root cannot be read now; nothing was written.",
            None,
            json!({"reason": reason.as_str()}),
        ),
        Refusal::OutsideRoot => error::error(
            "path_outside_root",
            "The path leaves its root through a symbolic link or a changed directory; nothing was written.",
            path_field,
            json!({}),
        ),
        Refusal::Exists { revision } => error::error(
            "already_exists",
            "Something is already at that path; nothing was written.",
            path_field,
            json!({"revision": revision}),
        ),
        Refusal::Conflict { current } => error::error(
            "revision_conflict",
            "The file changed since the revision this write is based on; nothing was written.",
            Some("/params/expected_revision"),
            json!({"current_revision": current}),
        ),
        Refusal::NotADirectory => invalid_params(
            "A directory on the path is not a directory.",
            path_field.unwrap_or("/params"),
            json!({}),
        ),
        Refusal::Io(detail) | Refusal::Store(detail) => internal(detail),
        Refusal::Crashed(point) => internal(point.as_str().to_owned()),
    }
}

/// `invalid_params` for creation content that holds an `id` (`spec/format/parsing.md`).
fn id_present() -> Box<ProtocolError> {
    invalid_params(
        "A new command\u{2019}s ID is generated; the content has one.",
        "/params/content",
        json!({"reason": "id_present"}),
    )
}

fn has_id_refusal() -> Box<ProtocolError> {
    error::error(
        "not_adoptable",
        "The file already has an ID.",
        Some("/params/path"),
        json!({"reason": "has_id"}),
    )
}

/// The file an update's `edits` leave: each `old` replaced by its `new`, in order, in the text
/// the edits before it left, starting from `current`, the file at the expected revision. An
/// `old` that isn't there is `edit_not_found`, and one that is there more than once
/// `edit_not_unique`, at that edit's `old`.
fn apply_edits(current: Vec<u8>, edits: &[ProposalEdit]) -> Result<Vec<u8>, Box<ProtocolError>> {
    edits
        .iter()
        .enumerate()
        .try_fold(current, |text, (index, edit)| {
            let old = edit.old.as_bytes();
            let field = format!("/params/edits/{index}/old");
            let mut at = (0..=text.len().saturating_sub(old.len()))
                .filter(|&start| !old.is_empty() && text[start..].starts_with(old));
            match (at.next(), at.next()) {
                (Some(start), None) => {
                    let mut edited = text[..start].to_vec();
                    edited.extend_from_slice(edit.new.as_bytes());
                    edited.extend_from_slice(&text[start + old.len()..]);
                    Ok(edited)
                }
                (Some(_), Some(_)) => Err(invalid_params(
                    "This text is in the file more than once, so the edit can\u{2019}t tell which to replace: include more of the text around it.",
                    &field,
                    json!({"reason": "edit_not_unique"}),
                )),
                (None, _) => Err(invalid_params(
                    "This text isn\u{2019}t in the file at the expected revision, as the edits before it left it.",
                    &field,
                    json!({"reason": "edit_not_found"}),
                )),
            }
        })
}

/// `validation_failed` with the content's diagnostics.
fn validation_failed(diagnostics: Vec<WireDiagnostic>) -> Box<ProtocolError> {
    let mut error = error::error(
        "validation_failed",
        "The proposed file isn\u{2019}t a valid command; nothing was written.",
        Some("/params/content"),
        json!({}),
    );
    error.diagnostics = diagnostics;
    error
}

/// A newly generated command ID.
fn new_command_id() -> Result<String, Box<ProtocolError>> {
    let mut random = [0u8; 16];
    crate::platform::random_bytes(&mut random)
        .map_err(|e| internal(format!("random bytes for a command ID: {e}")))?;
    Ok(ids::command_id(&random))
}

/// Wire diagnostics of format diagnostics located in `bytes`.
fn wire(source: &str, bytes: &[u8], diagnostics: &[Diagnostic]) -> Vec<WireDiagnostic> {
    diagnostics
        .iter()
        .map(|found| spans::diagnostic(source, bytes, found))
        .collect()
}

/// The catalogue with `entry` at its path, conflicts marked and sorted, and the entry's index.
fn with_entry(current: &Catalogue, entry: Entry) -> (Catalogue, usize) {
    let mut catalogue = current.clone();
    let (root_id, path) = (entry.root.root_id.clone(), entry.path.clone());
    catalogue
        .entries
        .retain(|known| !(known.root.root_id == root_id && known.path == path));
    catalogue.entries.push(entry);
    overcoil_catalogue::scan::mark_conflicts(&mut catalogue.entries);
    catalogue.sort();
    let index = catalogue
        .entries
        .iter()
        .position(|known| known.root.root_id == root_id && known.path == path)
        .unwrap_or_default();
    (catalogue, index)
}

/// The written file's composition diagnostics against the catalogue with it at `index`, and
/// whether one is an error.
fn composed(catalogue: &Catalogue, index: usize) -> (Vec<Diagnostic>, bool) {
    let found = composition_diagnostics(&catalogue.entries[index], catalogue);
    let failed = found.iter().any(|d| d.severity == Severity::Error);
    (found, failed)
}

/// Diagnostics of `file`, the file creation content becomes, located in the content.
fn in_content(content: &[u8], file: &[u8], diagnostics: &[Diagnostic]) -> Vec<Diagnostic> {
    diagnostics
        .iter()
        .map(|found| Diagnostic {
            span: locate(content, file, found.span),
            ..found.clone()
        })
        .collect()
}

/// The file the bytes make at the target, classified as a scan would.
fn classify(target: &Target, bytes: &[u8]) -> Entry {
    let absolute = target
        .path
        .split('/')
        .fold(target.root.path.clone(), |path, component| {
            path.join(component)
        });
    scan::classify(
        target.root.clone(),
        target.path.clone(),
        absolute,
        bytes.to_vec(),
        None,
    )
}

fn written_command(entry: &Entry, review_state: ReviewState) -> WrittenCommand {
    WrittenCommand {
        id: entry.id.clone().unwrap_or_default(),
        root: entry.root.name.clone(),
        name: entry.name.clone().unwrap_or_default(),
        source: Source {
            root: entry.root.name.clone(),
            path: entry.path.clone(),
        },
        full_file_revision: entry.full_file_revision.clone().unwrap_or_default(),
        review_state,
    }
}

/// The review state the chain gives the written file. Writing never changes the chain, so a
/// new command is proposed and a changed one keeps whatever its admission still covers.
async fn review_state(
    shared: &Arc<Shared>,
    entry: &Entry,
) -> Result<ReviewState, Box<ProtocolError>> {
    let (records, notes, archived, pins_changed) = review_facts(shared).await?;
    let chain = ChainView::new(&records);
    Ok(review(&chain, &notes, &archived, &pins_changed, entry)
        .0
        .unwrap_or(ReviewState::Proposed))
}

fn result<T: Serialize>(value: &T) -> Result<Map<String, Value>, Box<ProtocolError>> {
    to_map(value)
}

async fn accept_create(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
    catalogue: &Catalogue,
) -> Result<Accepted, Box<ProtocolError>> {
    let params: ProposalCreateParams = parse_params(params)?;
    check_path(&params.path)?;
    check_content(&params.content)?;
    let Some(registered) = shared
        .roots()
        .into_iter()
        .find(|r| r.root.name == params.root)
    else {
        return Err(error::error(
            "not_found",
            format!("No registered root is named {}.", params.root),
            Some("/params/root"),
            json!({"resource": "root"}),
        ));
    };
    let root = registered.root.clone();
    writable(caller, &root)?;
    check_scanned(&root, &params.path)?;
    let target = Target {
        root,
        path: params.path.clone(),
        reach: shared.reach(),
    };
    writes::inspect(&target, &Expect::Absent).map_err(|r| refused(r, Some("/params/path")))?;
    let content = params.content.as_bytes();
    let command_id = new_command_id()?;
    let (bytes, mut diagnostics) = match parse_document_creation(content, &command_id) {
        DocumentCreation::IdPresent => return Err(id_present()),
        DocumentCreation::Parsed {
            file,
            parsed,
            diagnostics,
        } => {
            let located = wire("request", content, &diagnostics);
            if !parsed.is_valid() {
                return Err(validation_failed(located));
            }
            (file, located)
        }
    };
    let (catalogue, index) = with_entry(catalogue, classify(&target, &bytes));
    let (found, failed) = composed(&catalogue, index);
    diagnostics.extend(wire(
        "request",
        content,
        &in_content(content, &bytes, &found),
    ));
    if failed {
        return Err(validation_failed(diagnostics));
    }
    name_free(
        &catalogue,
        &target,
        catalogue.entries[index].name.as_deref(),
    )?;
    let state = review_state(shared, &catalogue.entries[index]).await?;
    let slots = ops::saved_slots(shared).await?;
    let reviewed = ops::reviewed(
        &catalogue.entries[index],
        &found,
        &slots,
        "request",
        Some(content),
    )?;
    let result = result(&ProposalCreateResult {
        command: written_command(&catalogue.entries[index], state),
        diagnostics: reviewed.diagnostics,
        advisories: reviewed.advisories,
        diagnostics_omitted: reviewed.diagnostics_omitted,
        advisories_omitted: reviewed.advisories_omitted,
    })?;
    Ok(Accepted {
        target,
        expect: Expect::Absent,
        bytes,
        command_id,
        catalogue,
        index,
        result,
    })
}

async fn accept_update(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
    catalogue: &Catalogue,
) -> Result<Accepted, Box<ProtocolError>> {
    let params: ProposalUpdateParams = parse_params(params)?;
    check_revision(&params.expected_revision, "/params/expected_revision")?;
    if let Some(content) = &params.content {
        check_content(content)?;
    }
    let (entry, conflict) = resolve(caller, catalogue, &params.command)?;
    if conflict.len() > 1 {
        return Err(identity_conflict(&conflict));
    }
    let Some(command_id) = entry.id.clone() else {
        return Err(error::error(
            "command_not_found",
            format!("No command matches {}.", params.command),
            Some("/params/command"),
            json!({"reference": params.command}),
        ));
    };
    writable(caller, &entry.root)?;
    let target = Target {
        root: entry.root.clone(),
        path: entry.path.clone(),
        reach: shared.reach(),
    };
    let expect = Expect::Revision(params.expected_revision.clone());
    let current = writes::inspect(&target, &expect).map_err(|r| refused(r, None))?;
    let bytes = match (params.content, params.edits) {
        (Some(content), None) => content.into_bytes(),
        (None, Some(edits)) => {
            let edited = apply_edits(current.unwrap_or_default(), &edits)?;
            let text = String::from_utf8(edited).map_err(|_| validation_failed(Vec::new()))?;
            check_content(&text)?;
            text.into_bytes()
        }
        _ => {
            return Err(invalid_params(
                "An update gives either content or edits.",
                "/params",
                json!({}),
            ));
        }
    };
    let parsed = parse_document(&bytes);
    let located = |diagnostics: &[Diagnostic]| wire("request", &bytes, diagnostics);
    let id = match &parsed.document {
        Some(Document::V1(command)) => &command.frontmatter.id,
        Some(Document::V2(command)) => &command.frontmatter.id,
        None => return Err(validation_failed(located(&parsed.diagnostics))),
    };
    if *id != command_id {
        return Err(invalid_params(
            "A command\u{2019}s ID never changes.",
            "/params/content",
            json!({"reason": "id_changed"}),
        ));
    }
    let written = classify(&target, &bytes);
    let renamed = written.name != entry.name;
    let (catalogue, index) = with_entry(catalogue, written);
    let (found, failed) = composed(&catalogue, index);
    let mut diagnostics = located(&parsed.diagnostics);
    diagnostics.extend(located(&found));
    if failed {
        return Err(validation_failed(diagnostics));
    }
    if renamed {
        name_free(
            &catalogue,
            &target,
            catalogue.entries[index].name.as_deref(),
        )?;
    }
    let state = review_state(shared, &catalogue.entries[index]).await?;
    let slots = ops::saved_slots(shared).await?;
    let reviewed = ops::reviewed(&catalogue.entries[index], &found, &slots, "request", None)?;
    let result = result(&ProposalUpdateResult {
        command: written_command(&catalogue.entries[index], state),
        previous_revision: params.expected_revision,
        diagnostics: reviewed.diagnostics,
        advisories: reviewed.advisories,
        diagnostics_omitted: reviewed.diagnostics_omitted,
        advisories_omitted: reviewed.advisories_omitted,
    })?;
    Ok(Accepted {
        target,
        expect,
        bytes,
        command_id,
        catalogue,
        index,
        result,
    })
}

async fn accept_adopt(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
    catalogue: &Catalogue,
) -> Result<Accepted, Box<ProtocolError>> {
    let params: ProposalAdoptParams = parse_params(params)?;
    check_path(&params.path)?;
    check_revision(&params.expected_revision, "/params/expected_revision")?;
    let reference = format!("{}/{}", params.root, params.path);
    let not_found = |field: &str| {
        error::error(
            "command_not_found",
            format!("No catalogue entry is at {reference}."),
            Some(field),
            json!({"reference": reference}),
        )
    };
    let Some(registered) = shared
        .roots()
        .into_iter()
        .find(|r| r.root.name == params.root)
    else {
        return Err(not_found("/params/root"));
    };
    writable(caller, &registered.root)?;
    check_scanned(&registered.root, &params.path)?;
    let Some(entry) = catalogue
        .entries
        .iter()
        .find(|known| known.root.root_id == registered.root.root_id && known.path == params.path)
    else {
        return Err(not_found("/params/path"));
    };
    let target = Target {
        root: entry.root.clone(),
        path: entry.path.clone(),
        reach: shared.reach(),
    };
    let expect = Expect::Revision(params.expected_revision.clone());
    let current = writes::inspect(&target, &expect)
        .map_err(|r| refused(r, Some("/params/path")))?
        .unwrap_or_default();
    if entry.id.is_some() || has_id(&current) {
        return Err(has_id_refusal());
    }
    let source = entry.source_name();
    let command_id = new_command_id()?;
    let not_adoptable = |diagnostics: Vec<WireDiagnostic>| {
        let mut error = error::error(
            "not_adoptable",
            "The file has problems besides its missing ID.",
            Some("/params/path"),
            json!({"reason": "invalid"}),
        );
        error.diagnostics = diagnostics;
        error
    };
    let (bytes, diagnostics) = match parse_document_creation(&current, &command_id) {
        DocumentCreation::Parsed {
            file,
            parsed,
            diagnostics,
        } if parsed.is_valid() => (file, diagnostics),
        DocumentCreation::Parsed { diagnostics, .. } => {
            return Err(not_adoptable(wire(&source, &current, &diagnostics)));
        }
        DocumentCreation::IdPresent => return Err(has_id_refusal()),
    };
    let (catalogue, index) = with_entry(catalogue, classify(&target, &bytes));
    let (found, failed) = composed(&catalogue, index);
    if failed {
        let mut all = diagnostics;
        all.extend(in_content(&current, &bytes, &found));
        return Err(not_adoptable(wire(&source, &current, &all)));
    }
    let state = review_state(shared, &catalogue.entries[index]).await?;
    let result = result(&ProposalAdoptResult {
        command: written_command(&catalogue.entries[index], state),
    })?;
    Ok(Accepted {
        target,
        expect,
        bytes,
        command_id,
        catalogue,
        index,
        result,
    })
}

/// Which write an operation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Create,
    Update,
    Adopt,
    /// `proposal.archive`, whose file leaves its folder into a tombstone
    /// ([`crate::lifecycle::archive_proposal`]).
    Archive,
}

/// Serves one write operation: deduplication, the operation's checks, the managed write, and
/// the swap of the served catalogue.
pub async fn serve(shared: &Arc<Shared>, caller: &Caller, request: &Request, kind: Kind) -> Answer {
    let Some(request_id) = request.request_id.clone() else {
        return Answer {
            result: Err(error::error(
                "invalid_envelope",
                format!("{} carries a request_id.", request.op),
                Some("/request_id"),
                json!({}),
            )),
            request_id: None,
            deduplicated: None,
        };
    };
    let mut answer = Answer {
        result: Err(error::simple("internal_error", "unset")),
        request_id: Some(request_id.clone()),
        deduplicated: Some(false),
    };
    let _writer = shared.writer.lock().await;
    answer.result = submit(
        shared,
        caller,
        request,
        &request_id,
        kind,
        &mut answer.deduplicated,
    )
    .await;
    answer
}

async fn submit(
    shared: &Arc<Shared>,
    caller: &Caller,
    request: &Request,
    request_id: &str,
    kind: Kind,
    deduplicated: &mut Option<bool>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let principal_id = caller.principal.principal_id.clone();
    let params_digest =
        digests::sha256_hex(Value::Object(request.params.clone()).to_string().as_bytes());
    let lookup = (principal_id.clone(), request_id.to_owned());
    let earlier = shared
        .with_store(move |store| store.earlier_submission(&lookup.0, &lookup.1))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    if let Some(earlier) = earlier {
        return match earlier.result_json {
            Some(result_json)
                if earlier.op == request.op && earlier.params_digest == params_digest =>
            {
                *deduplicated = Some(true);
                serde_json::from_str(&result_json)
                    .map_err(|e| internal(format!("the recorded result: {e}")))
            }
            _ => Err(error::error(
                "request_id_conflict",
                "This request ID was used with different parameters.",
                Some("/request_id"),
                json!({"op": earlier.op}),
            )),
        };
    }

    let submission = Submission {
        principal_id: principal_id.clone(),
        request_id: request_id.to_owned(),
        op: request.op.clone(),
        params_digest: params_digest.clone(),
        submitted_at: shared.now_ms(),
    };
    let current = shared.catalogue();
    let accepted = match kind {
        Kind::Create => accept_create(shared, caller, &request.params, &current).await?,
        Kind::Update => accept_update(shared, caller, &request.params, &current).await?,
        Kind::Adopt => accept_adopt(shared, caller, &request.params, &current).await?,
        Kind::Archive => {
            return crate::lifecycle::archive_proposal(shared, caller, &request.params, submission)
                .await;
        }
    };
    let now = shared.now_ms();
    let entry = &accepted.catalogue.entries[accepted.index];
    let result_json = Value::Object(accepted.result.clone()).to_string();
    let plan = Plan {
        target: accepted.target.clone(),
        expect: accepted.expect.clone(),
        bytes: accepted.bytes.clone(),
        record: WriteRecord {
            revision: NewRevision {
                command_id: accepted.command_id.clone(),
                full_file_revision: overcoil_format::full_file_revision(&accepted.bytes),
                origin: match kind {
                    Kind::Adopt => RevisionOrigin::Adoption,
                    Kind::Create | Kind::Update | Kind::Archive => RevisionOrigin::Managed,
                },
                written_by: Some(principal_id.clone()),
                first_observed_at: now,
                source: accepted.bytes.clone(),
            },
            row: row_from_entry(entry, now),
            request: Submission {
                submitted_at: now,
                ..submission
            },
            result_json,
        },
        now_ms: now,
    };
    let path_field = match kind {
        Kind::Update | Kind::Archive => None,
        Kind::Create | Kind::Adopt => Some("/params/path"),
    };
    let writing = Arc::clone(shared);
    let identity =
        tokio::task::spawn_blocking(move || writes::write(&writing.store, &plan, &mut |_| false))
            .await
            .map_err(|e| internal(format!("write task: {e}")))?
            .map_err(|r| refused(r, path_field))?;

    let Accepted {
        mut catalogue,
        index,
        result,
        ..
    } = accepted;
    catalogue.entries[index].identity = Some(identity);
    shared.set_catalogue(catalogue);
    // The export follows the written file's `buttons` (`spec/export/manifest.md`).
    crate::exports::follow(shared).await;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_follow_the_schema_and_name_md_files() {
        for good in ["a.md", "reports/log-report.md", "a b/c.md", ".hidden/x.md"] {
            assert!(check_path(good).is_ok(), "{good}");
        }
        for bad in [
            "/abs.md",
            "../up.md",
            "a/../b.md",
            "./a.md",
            "a/./b.md",
            "a//b.md",
            "a.txt",
            "a/",
            "nul\0.md",
            "",
        ] {
            assert!(check_path(bad).is_err(), "{bad:?}");
        }
        assert!(check_path(&format!("{}.md", "a".repeat(1021))).is_ok());
        assert!(check_path(&format!("{}.md", "a".repeat(1022))).is_err());
    }

    #[test]
    fn revisions_are_printable_ascii_up_to_128() {
        assert!(check_revision(&"a".repeat(128), "/params/expected_revision").is_ok());
        assert!(check_revision(&"a".repeat(129), "/params/expected_revision").is_err());
        assert!(check_revision("", "/params/expected_revision").is_err());
        assert!(check_revision("has space", "/params/expected_revision").is_err());
    }

    #[test]
    fn content_is_bounded_in_characters_then_bytes() {
        assert!(check_content(&"a".repeat(MAX_FILE_SIZE)).is_ok());
        let error = check_content(&"a".repeat(MAX_FILE_SIZE + 1)).unwrap_err();
        assert_eq!(error.code, "invalid_params");
        let error = check_content(&"\u{e9}".repeat(MAX_FILE_SIZE / 2 + 1)).unwrap_err();
        assert_eq!(error.code, "too_large");
        assert_eq!(error.details["limit"], json!(MAX_FILE_SIZE));
    }

    #[test]
    fn diagnostics_of_an_inserted_id_are_located_in_the_original() {
        // The content lacks every required member and the Run section; the Run section's
        // diagnostic sits after the inserted ID, so its offset moves back.
        let original = b"---\novercoil: 1\n---\n";
        let DocumentCreation::Parsed {
            file, diagnostics, ..
        } = parse_document_creation(original, "00000000-0000-4000-8000-000000000000")
        else {
            panic!("creation content");
        };
        assert!(file.len() > original.len());
        let located = wire("request", original, &diagnostics);
        // Exactly the diagnostics the content has on its own, except the missing ID.
        let expected: Vec<WireDiagnostic> = parse_document(original)
            .diagnostics
            .iter()
            .filter(|d| d.field.as_deref() != Some("/id"))
            .map(|d| spans::diagnostic("request", original, d))
            .collect();
        assert_eq!(located, expected);
        assert!(located.iter().any(|d| d.spans[0].start.offset == 20));
    }
}
