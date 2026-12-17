//! `export.status` and `export.raycast` (`spec/protocol/operations.md`): the Raycast export
//! manifest, and keeping the export folder holding exactly the shims of the commands whose files
//! list `raycast` (`spec/export/manifest.md`, following the files), at start, after each
//! catalogue change and when `export.raycast` asks; and the one-time move of the exports into the
//! command files (`spec/policy/approval.md`, buttons).
//!
//! The shims, the plan and its execution are `overcoil_integrations::export`'s; this module
//! picks the commands from the served catalogue, runs under the writer lock, and commits the
//! `export` transaction (`spec/storage/transactions.md`). Exporting decides nothing for the
//! person: a shim runs a command through `overcoil run`, which passes every gate.

use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_catalogue::{Catalogue, Entry};
use overcoil_format::Button;
use overcoil_integrations::export::{
    self as shims, Change, CommandFile, Reason, Row, Shim, State, apply, look, plan, shim, state,
};
use overcoil_protocol::envelope::{ProtocolError, Request};
use overcoil_protocol::ops::CatalogueState;
use overcoil_protocol::ops::{
    ExportChange, ExportConflict, ExportConflictReason, ExportEntry, ExportFile,
    ExportRaycastParams, ExportRaycastResult, ExportState, ExportStatusParams, ExportStatusResult,
    ExportWritten, RaycastRefusal, RaycastRefusalReason,
};
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::exports::{ExportRow, MoveOutcome, MoveReason, MoveRow};
use overcoil_store::instant::to_time;
use overcoil_store::policy::{FileMove, Moved, Payload};
use overcoil_store::runs::Request as Submission;

use crate::digests;
use crate::error;
use crate::notifications;
use crate::ops::{Answer, Caller, Paging, answer, internal, parse_params, to_map};
use crate::runtime_log::{Failure, MoveIntoFiles, RaycastExport};
use crate::server::Shared;
use crate::writes::{self, Expect, Refusal, Target};

/// The command-line tool a shim calls: the link the installation puts in `~/.local/bin`, under
/// the login user's home (`spec/export/raycast.md`).
pub(crate) fn cli_path(shared: &Shared) -> String {
    shared
        .user
        .home
        .join(".local/bin/overcoil")
        .to_string_lossy()
        .into_owned()
}

fn folder_text(shared: &Shared) -> String {
    shared.paths.raycast_exports.to_string_lossy().into_owned()
}

/// The shim an entry gives, or why it can't be exported, as its `raycast_refusal` says it
/// (`spec/export/raycast.md`, which commands can be exported): `inputs` with the parameters
/// no argument can carry, `sensitive` with them when every one is sensitive, `service` for a
/// service, or `unavailable` for an entry that isn't present and valid. A version 1 command, a version 2 work command and a flow each give one.
/// Both the export and the catalogue's `raycast_refusal` read it, so they never disagree.
pub(crate) fn exportable(entry: &Entry, cli: &str) -> Result<Shim, RaycastRefusal> {
    let refusal = |reason, parameters| RaycastRefusal { reason, parameters };
    let file: Option<CommandFile<'_>> = entry
        .command
        .as_ref()
        .map(CommandFile::from)
        .or_else(|| entry.version_2.as_deref().map(CommandFile::from));
    let Some(file) = file else {
        return Err(refusal(RaycastRefusalReason::Unavailable, Vec::new()));
    };
    let valid = entry.is_present() && entry.state == CatalogueState::Valid;
    match shim(file, cli) {
        Err(shims::NotExportable::Service) => {
            Err(refusal(RaycastRefusalReason::Service, Vec::new()))
        }
        _ if !valid => Err(refusal(RaycastRefusalReason::Unavailable, Vec::new())),
        Ok(built) => Ok(built),
        Err(shims::NotExportable::Inputs { names }) => {
            Err(refusal(RaycastRefusalReason::Inputs, names))
        }
        Err(shims::NotExportable::Sensitive { names }) => {
            Err(refusal(RaycastRefusalReason::Sensitive, names))
        }
        Err(shims::NotExportable::NoId) => {
            Err(refusal(RaycastRefusalReason::Unavailable, Vec::new()))
        }
    }
}

/// The shim a command gives now: its one entry's, when that entry can be exported, or none.
fn shim_now(catalogue: &Catalogue, command_id: &str, cli: &str) -> Option<Shim> {
    match catalogue.by_id(command_id).as_slice() {
        [entry] => exportable(entry, cli).ok(),
        _ => None,
    }
}

fn to_row(row: &ExportRow) -> Row {
    Row {
        path: PathBuf::from(&row.path),
        command_id: row.command_id.clone(),
        schema_digest: row.schema_digest.clone(),
        metadata_revision: row.metadata_revision.clone(),
        generated_hash: row.generated_hash.clone(),
    }
}

/// A path relative to the export folder: the file's name, since every row is in the folder.
fn relative(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

async fn rows(shared: &Arc<Shared>) -> Result<Vec<ExportRow>, Box<ProtocolError>> {
    shared
        .with_store(|store| store.raycast_exports())
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))
}

/// `export.status`: the export folder's rows, each with its state now.
pub async fn export_status(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(status(shared, caller, params).await)
}

async fn status(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: ExportStatusParams = parse_params(params)?;
    let paging = Paging::read(
        caller,
        "export.status",
        &json!({"target": params.target}),
        params.page.as_ref(),
    )?;
    let folder = shared.paths.raycast_exports.clone();
    let catalogue = shared.catalogue();
    let cli = cli_path(shared);
    let items: Vec<ExportEntry> = rows(shared)
        .await?
        .iter()
        .filter(|row| Path::new(&row.path).parent() == Some(folder.as_path()))
        .map(|row| {
            let now = shim_now(&catalogue, &row.command_id, &cli);
            let found = state(&to_row(row), &look(Path::new(&row.path)), now.as_ref());
            ExportEntry {
                command_id: row.command_id.clone(),
                path: relative(Path::new(&row.path)),
                schema_revision: row.schema_digest.clone(),
                metadata_revision: row.metadata_revision.clone(),
                generated_file_hash: row.generated_hash.clone(),
                generated_at: to_time(row.generated_at),
                state: match found {
                    State::Current => ExportState::Current,
                    State::Stale => ExportState::Stale,
                    State::UserEdited => ExportState::UserEdited,
                    State::Missing => ExportState::Missing,
                },
            }
        })
        .collect();
    let page = paging.take(items);
    to_map(&ExportStatusResult {
        folder: folder_text(shared),
        items: page.items,
        next_cursor: page.next_cursor,
    })
}

/// The shims the export holds now: one for each present, valid command whose file lists
/// `raycast` and that can be exported, by ID once. An ID several present files claim gives none,
/// since none of them is the command (`spec/export/manifest.md`, following the files).
fn followed(catalogue: &Catalogue, cli: &str) -> Vec<Shim> {
    let mut wanted: Vec<Shim> = Vec::new();
    for entry in &catalogue.entries {
        let Some(id) = entry.id.as_deref() else {
            continue;
        };
        let claimed = catalogue
            .by_id(id)
            .iter()
            .filter(|other| other.is_present())
            .count();
        if claimed != 1 || !entry.buttons().contains(&Button::Raycast) {
            continue;
        }
        if let Ok(built) = exportable(entry, cli)
            && !wanted.iter().any(|s| s.command_id == built.command_id)
        {
            wanted.push(built);
        }
    }
    wanted
}

/// What carrying out an export found: its result, the rows the folder holds afterwards, and
/// whether anything changed on disk or in the rows.
struct CarriedOut {
    result: ExportRaycastResult,
    rows: Vec<ExportRow>,
    changed: bool,
}

/// Plans an export of `wanted` against the manifest and the folder and carries it out, creating
/// the folder when a shim needs it: steps 2 and 3 of the `export` transaction. The caller holds
/// the writer and commits the rows.
async fn carry_out(
    shared: &Arc<Shared>,
    wanted: &[Shim],
) -> Result<CarriedOut, Box<ProtocolError>> {
    let folder = shared.paths.raycast_exports.clone();
    let earlier: Vec<ExportRow> = rows(shared).await?;
    let manifest: Vec<Row> = earlier.iter().map(to_row).collect();
    let planned = plan(&folder, &manifest, wanted, look);
    if !planned.writes.is_empty() {
        ensure_folder(&folder)?;
    }
    let moved = apply(&planned).map_err(|e| internal(format!("writing the export: {e}")))?;

    let command_of = |path: &Path| {
        manifest
            .iter()
            .chain(planned.rows.iter())
            .find(|row| row.path == path)
            .map(|row| row.command_id.clone())
            .or_else(|| {
                wanted
                    .iter()
                    .find(|s| folder.join(&s.file_name) == path)
                    .map(|s| s.command_id.clone())
            })
            .unwrap_or_default()
    };
    let mut result = ExportRaycastResult {
        folder: folder_text(shared),
        written: Vec::new(),
        unchanged: Vec::new(),
        removed: Vec::new(),
        conflicts: Vec::new(),
    };
    // A path that changed after planning was left alone: it is a conflict, and its row stays
    // as it was.
    let mut kept_rows: Vec<Row> = planned.rows.clone();
    for path in &moved {
        result.conflicts.push(ExportConflict {
            command_id: command_of(path),
            path: relative(path),
            reason: ExportConflictReason::NotOwned,
        });
        kept_rows.retain(|row| &row.path != path);
        if let Some(old) = manifest.iter().find(|row| &row.path == path) {
            kept_rows.push(old.clone());
        }
    }
    for write in planned.writes.iter().filter(|w| !moved.contains(&w.path)) {
        result.written.push(ExportWritten {
            command_id: command_of(&write.path),
            path: relative(&write.path),
            change: match write.change {
                Change::Added => ExportChange::Added,
                Change::Changed => ExportChange::Changed,
            },
        });
    }
    for path in &planned.unchanged {
        result.unchanged.push(ExportFile {
            command_id: command_of(path),
            path: relative(path),
        });
    }
    for removal in planned.removals.iter().filter(|r| !moved.contains(&r.path)) {
        result.removed.push(ExportFile {
            command_id: command_of(&removal.path),
            path: relative(&removal.path),
        });
    }
    for conflict in &planned.conflicts {
        result.conflicts.push(ExportConflict {
            command_id: conflict.command_id.clone(),
            path: relative(&conflict.path),
            reason: match conflict.reason {
                Reason::UserEdited => ExportConflictReason::UserEdited,
                Reason::NotOwned => ExportConflictReason::NotOwned,
            },
        });
    }

    let now = shared.now_ms();
    let mut store_rows: Vec<ExportRow> = kept_rows
        .iter()
        .map(|row| {
            let path = row.path.to_string_lossy().into_owned();
            // A row the plan kept as it was keeps its time; a written or unchanged one is now.
            let kept = earlier.iter().find(|old| {
                old.path == path
                    && old.generated_hash == row.generated_hash
                    && old.schema_digest == row.schema_digest
                    && old.metadata_revision == row.metadata_revision
            });
            ExportRow {
                path,
                command_id: row.command_id.clone(),
                schema_digest: row.schema_digest.clone(),
                metadata_revision: row.metadata_revision.clone(),
                generated_hash: row.generated_hash.clone(),
                generated_at: kept.map_or(now, |old| old.generated_at),
            }
        })
        .collect();
    store_rows.sort_by(|a, b| a.path.cmp(&b.path));
    let mut before: Vec<ExportRow> = earlier
        .into_iter()
        .filter(|row| Path::new(&row.path).parent() == Some(folder.as_path()))
        .collect();
    before.sort_by(|a, b| a.path.cmp(&b.path));
    let changed = !result.written.is_empty() || !result.removed.is_empty() || before != store_rows;
    Ok(CarriedOut {
        result,
        rows: store_rows,
        changed,
    })
}

/// Brings the export in step with the files on the runtime's own: at start and after each
/// catalogue change (`spec/export/manifest.md`, following the files), once the move of the
/// exports into the files has settled. The caller holds
/// `Shared::writer`. It commits the rows only when something changed, and keeps the move's
/// attention item current. A failure is reported and leaves the export as it was; the next
/// catalogue change follows the files again.
pub(crate) async fn follow(shared: &Arc<Shared>) {
    // Until the one-time move has settled every command, the files don't yet say which exports
    // they hold: a scan before it, such as the schedule move's at start, or every scan of a store
    // in lockdown, leaves the export as it is.
    let pending = shared
        .with_store(|store| store.raycast_moves())
        .await
        .ok()
        .and_then(Result::ok)
        .is_none_or(|rows| rows.iter().any(|row| row.outcome.is_none()));
    if pending {
        return;
    }
    let catalogue = shared.catalogue();
    let wanted = followed(&catalogue, &cli_path(shared));
    match carry_out(shared, &wanted).await {
        Ok(carried) if carried.changed => {
            let folder = folder_text(shared);
            let committed = shared
                .with_store(move |store| store.record_followed_export(&folder, &carried.rows))
                .await;
            let failed = match committed {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(error) => Some(error),
            };
            if let Some(error) = failed {
                eprintln!("overcoil-runtime: recording the Raycast export failed: {error}");
                shared
                    .log
                    .failed(Failure::RaycastExport(RaycastExport::Record));
            }
        }
        Ok(_) => {}
        Err(error) => {
            eprintln!(
                "overcoil-runtime: following the files in the Raycast export failed: {}",
                error.message
            );
            shared
                .log
                .failed(Failure::RaycastExport(RaycastExport::Follow));
        }
    }
    settle_move_item(shared, &catalogue).await;
}

/// `export.raycast`: a deduplicated export of the commands whose files list `raycast`, at once.
pub async fn export_raycast(shared: &Arc<Shared>, caller: &Caller, request: &Request) -> Answer {
    let Some(request_id) = request.request_id.clone() else {
        return answer(Err(error::error(
            "invalid_envelope",
            "export.raycast carries a request_id.",
            Some("/request_id"),
            json!({}),
        )));
    };
    let mut out = Answer {
        result: Err(error::simple("internal_error", "unset")),
        request_id: Some(request_id.clone()),
        deduplicated: Some(false),
    };
    // Serialized with every managed write, from the deduplication check to the commit.
    let _writer = shared.writer.lock().await;
    let digest = digests::sha256_hex(Value::Object(request.params.clone()).to_string().as_bytes());
    out.result = match replay(shared, caller, request, &request_id, &digest).await {
        Ok(Some(result)) => {
            out.deduplicated = Some(true);
            Ok(result)
        }
        Ok(None) => export(shared, caller, request, &request_id, &digest).await,
        Err(refusal) => Err(refusal),
    };
    out
}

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

/// The export folder, created with mode `0700` when it is absent. Anything but a real directory
/// there is refused rather than followed.
fn ensure_folder(folder: &Path) -> Result<(), Box<ProtocolError>> {
    match fs::symlink_metadata(folder) {
        Ok(meta) if meta.file_type().is_dir() => Ok(()),
        Ok(_) => Err(internal(format!(
            "the export folder {} isn\u{2019}t a directory",
            folder.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .map_err(|e| internal(format!("{}: {e}", folder.display()))),
        Err(error) => Err(internal(format!("{}: {error}", folder.display()))),
    }
}

async fn export(
    shared: &Arc<Shared>,
    caller: &Caller,
    request: &Request,
    request_id: &str,
    digest: &str,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let ExportRaycastParams {} = parse_params(&request.params)?;
    let catalogue = shared.catalogue();
    let wanted = followed(&catalogue, &cli_path(shared));
    let carried = carry_out(shared, &wanted).await?;
    let result = to_map(&carried.result)?;
    let submission = Submission {
        principal_id: caller.principal.principal_id.clone(),
        request_id: request_id.to_owned(),
        op: request.op.clone(),
        params_digest: digest.to_owned(),
        submitted_at: shared.now_ms(),
    };
    let result_json = Value::Object(result.clone()).to_string();
    let folder_text = folder_text(shared);
    let store_rows = carried.rows;
    shared
        .with_store(move |store| {
            store.record_export(&folder_text, &store_rows, &submission, &result_json)
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    settle_move_item(shared, &catalogue).await;
    Ok(result)
}

/// What the start does for the export, holding the writer before anything else is served: the
/// export folder created when it is absent, the one-time move of the exports into the files when
/// the store still has it pending, and the export brought in step with the files.
pub(crate) async fn at_start(shared: &Arc<Shared>, now: i64) {
    let _writer = shared.writer.lock().await;
    // Raycast reads only the folders the person adds in its settings, so the folder is there
    // to add before any command has the button (`spec/export/raycast.md`, where Raycast finds
    // the shims).
    if let Err(error) = ensure_folder(&shared.paths.raycast_exports) {
        eprintln!(
            "overcoil-runtime: creating the Raycast export folder failed: {}",
            error.message
        );
        shared
            .log
            .failed(Failure::RaycastExport(RaycastExport::Folder));
    }
    if let Err(error) = move_into_files(shared, now).await {
        eprintln!("overcoil-runtime: moving the Raycast exports into their files failed: {error}");
        shared
            .log
            .failed(Failure::FileMove(MoveIntoFiles::RaycastExports));
    }
    follow(shared).await;
}

/// Writes `raycast` into the `buttons` of each command whose move row is pending, settling each
/// row, then scans the roots again when it wrote a file, so the served catalogue holds the
/// written files before the export follows them.
async fn move_into_files(shared: &Arc<Shared>, now: i64) -> Result<(), String> {
    let pending: Vec<MoveRow> = shared
        .with_store(|store| store.raycast_moves())
        .await?
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|row| row.outcome.is_none())
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let catalogue = shared.catalogue();
    let mut wrote = false;
    for row in pending {
        let held = Arc::clone(shared);
        let served = Arc::clone(&catalogue);
        let command_id = row.command_id.clone();
        let moved = tokio::task::spawn_blocking(move || move_one(&held, &served, &row, now))
            .await
            .map_err(|e| e.to_string())?;
        // A move whose approval can't be carried over through the chain now, as in a lockdown,
        // stays pending for the next start and writes nothing.
        let Some((outcome, revision)) = moved else {
            continue;
        };
        wrote |= outcome == MoveOutcome::Written;
        shared
            .with_store(move |store| {
                store.settle_raycast_move(&command_id, outcome, revision.as_ref(), now)
            })
            .await?
            .map_err(|e| e.to_string())?;
    }
    if wrote {
        crate::catalogue::refresh(shared, now).await;
    }
    Ok(())
}

/// Moves one command's export into its file, as a managed edit that adds `raycast` to its
/// `buttons`, or the member at the end of the frontmatter, and changes no other byte: the
/// outcome, and the revision written when it wrote one. None leaves the row pending: the
/// approval in force couldn't be carried over through the chain.
fn move_one(
    shared: &Shared,
    catalogue: &Catalogue,
    row: &MoveRow,
    now: i64,
) -> Option<(MoveOutcome, Option<NewRevision>)> {
    let not_written = |reason| Some((MoveOutcome::NotWritten(reason), None));
    let entries = catalogue.by_id(&row.command_id);
    let present: Vec<&&Entry> = entries.iter().filter(|entry| entry.is_present()).collect();
    let entry = match present.as_slice() {
        [] if entries
            .iter()
            .any(|entry| entry.state == CatalogueState::Unavailable) =>
        {
            return not_written(MoveReason::Unavailable);
        }
        [] => return not_written(MoveReason::Missing),
        [entry] if entry.state != CatalogueState::IdentityConflict => **entry,
        _ => return not_written(MoveReason::IdentityConflict),
    };
    let Some(revision) = entry.full_file_revision.clone() else {
        return not_written(MoveReason::Missing);
    };
    let target = Target {
        root: entry.root.clone(),
        path: entry.path.clone(),
        reach: shared.reach(),
    };
    let refused = |refusal: Refusal| match refusal {
        Refusal::RootUnavailable(_) => not_written(MoveReason::Unavailable),
        _ => not_written(MoveReason::Refused),
    };
    let bytes = match writes::inspect(&target, &Expect::Revision(revision.clone())) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return not_written(MoveReason::Missing),
        Err(refusal) => return refused(refusal),
    };
    let written = |bytes: Vec<u8>| NewRevision {
        command_id: row.command_id.clone(),
        full_file_revision: overcoil_format::full_file_revision(&bytes),
        origin: RevisionOrigin::Managed,
        written_by: None,
        first_observed_at: now,
        source: bytes,
    };
    // A start after a crash between recording the revision and the rename finds the move's own
    // file there.
    if row.revision.as_deref() == Some(revision.as_str()) {
        return Some((MoveOutcome::Written, Some(written(bytes))));
    }
    let Some(before) = overcoil_format::parse_document(&bytes).document else {
        return not_written(MoveReason::Invalid);
    };
    let mut listed = before.buttons();
    if listed.contains(&Button::Raycast) {
        return Some((MoveOutcome::Listed, None));
    }
    listed.push(Button::Raycast);
    let listed = Button::listed(Some(&listed));
    let value = Value::Array(
        listed
            .iter()
            .map(|button| Value::String(button.as_str().to_owned()))
            .collect(),
    );
    let Ok(edited) = overcoil_format::set_member(&bytes, "buttons", &value) else {
        return not_written(MoveReason::Invalid);
    };
    // The member is outside the executable digest; an edit that changed anything the approval
    // covers, or left the file invalid, isn't the move's.
    let unchanged = overcoil_format::parse_document(&edited)
        .document
        .is_some_and(|after| {
            after.executable_digest() == before.executable_digest()
                && after.schema_digest() == before.schema_digest()
                && after.buttons() == listed
        });
    if !unchanged {
        return not_written(MoveReason::Invalid);
    }
    let new_revision = overcoil_format::full_file_revision(&edited);
    {
        let mut store = shared
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        carry_over(
            &mut store,
            &row.command_id,
            &before.executable_digest(),
            &new_revision,
            now,
        )?;
        if store
            .begin_raycast_move(&row.command_id, &new_revision)
            .is_err()
        {
            return not_written(MoveReason::Refused);
        }
    }
    match writes::place(
        &shared.store,
        &target,
        &Expect::Revision(revision),
        &edited,
        &row.command_id,
        now,
        &mut |_| false,
    ) {
        Ok(_) => Some((MoveOutcome::Written, Some(written(edited)))),
        Err(refusal) => refused(refusal),
    }
}

/// Carries the command's approval in force over to the `raycast` line the move is about to
/// write, before it writes it: a signed `file_move` record naming the admission's generation and
/// executable digest and the revision written (`spec/policy/approval.md`, buttons). Only an
/// admission of the file's executable digest is carried over, and a record the chain already
/// holds, from a start a crash stopped, isn't appended again. None when the chain can't take the
/// record now: in a lockdown, or when the append fails.
fn carry_over(
    store: &mut overcoil_store::open::Store,
    command_id: &str,
    executable_digest: &str,
    full_file_revision: &str,
    now: i64,
) -> Option<()> {
    if store.integrity().lockdown().is_some() {
        return None;
    }
    let records = store.records().ok()?;
    let chain = crate::chain::ChainView::new(&records);
    let Some(admission) = chain
        .admission_in_force(command_id)
        .filter(|admission| admission.payload.executable_digest == executable_digest)
    else {
        return Some(());
    };
    let record = FileMove {
        command_id: command_id.to_owned(),
        executable_digest: admission.payload.executable_digest.clone(),
        full_file_revision: full_file_revision.to_owned(),
        generation: admission.payload.generation,
        moved: Moved::Raycast,
        schedule_ids: None,
        written_executable_digest: None,
    };
    if chain.raycast_move(command_id) == Some(&record) {
        return Some(());
    }
    store.append(Payload::FileMove(record), now).ok().map(drop)
}

/// Opens the move's attention item while a command the move couldn't write still has a file
/// that is there or can't be reached and doesn't list `raycast`, naming each, and clears it once
/// none is left (`spec/policy/approval.md`, buttons).
async fn settle_move_item(shared: &Arc<Shared>, catalogue: &Catalogue) {
    let rows = match shared.with_store(|store| store.raycast_moves()).await {
        Ok(Ok(rows)) => rows,
        _ => return,
    };
    let names: Vec<String> = rows
        .iter()
        .filter(|row| matches!(row.outcome, Some(MoveOutcome::NotWritten(_))))
        .filter_map(|row| {
            let entries = catalogue.by_id(&row.command_id);
            let listed = entries
                .iter()
                .any(|entry| entry.buttons().contains(&Button::Raycast));
            let there = entries
                .iter()
                .find(|entry| entry.state != CatalogueState::Missing)?;
            (!listed).then(|| there.name.clone().unwrap_or_else(|| row.command_id.clone()))
        })
        .collect();
    if names.is_empty() {
        shared
            .notified
            .clear(shared.notifier.as_ref(), notifications::RAYCAST_MOVE_ITEM);
    } else {
        shared.notified.open_once(
            shared.notifier.as_ref(),
            &notifications::raycast_move(&names),
            shared.settings.when_something_needs_you(),
        );
    }
}
