//! A command's lifecycle as the person decides it on the approval endpoint
//! (`spec/policy/decisions.md`, a command's lifecycle): disabling and enabling it, allowing it
//! parallel runs, revoking its approval, archiving its file into a tombstone and restoring it.
//! None needs presence.
//!
//! A disable and a revocation are appends of one record. An archive and a restore change a
//! command file, so they hold [`Shared::writer`] like every managed write, reach the file as a
//! write reaches its target ([`crate::writes`]) and follow the `archive` and `restore`
//! transactions of `spec/storage/transactions.md`: an archive commits the tombstone, the kept
//! revision and any revocation before it removes the file, and a restore puts the file in place
//! before it marks the tombstone restored. [`archive_file`] and [`restore_file`] are those
//! transactions over the store and the file system, public so the crash-point tests drive them;
//! each asks its `crash` argument at the points of `spec/storage/crash-points.json`, and the
//! runtime's own callers always answer no. Afterwards the catalogue is scanned again, so the
//! entry reads missing, or present, as the file system now says.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value, json};

use overcoil_catalogue::{Availability, Entry, FileIdentity, scan};
use overcoil_engine::locations::Reach;
use overcoil_format::full_file_revision;
use overcoil_protocol::decisions::{
    DecisionArchiveCommandParams, DecisionArchiveCommandResult, DecisionCommandSettingsParams,
    DecisionCommandSettingsResult, DecisionDisableCommandParams, DecisionDisableCommandResult,
    DecisionRestoreCommandParams, DecisionRestoreCommandResult, DecisionRevokeAdmissionParams,
    DecisionRevokeAdmissionResult, DisableCommandDecision, RestoreCommandDecision,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{ProposalArchiveParams, ProposalArchiveResult, ReviewState, Source};
use overcoil_protocol::presence::PresenceDecision;
use overcoil_store::catalogue::{CatalogueRow, NewRevision, RevisionOrigin};
use overcoil_store::chain::{AppendPoint, ChainRecord, StoreError};
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    CommandDisable, CommandSettings, Payload, PayloadKind, Revocation, RevocationSubject,
};
use overcoil_store::runs::Request as Submission;
use overcoil_store::tombstones::{Archive, Tombstone};

use crate::catalogue::{self, row_from_entry};
use crate::chain::ChainView;
use crate::decisions::{checked_presence, internal, invalidate_after, store_error, to_map};
use crate::error;
use crate::ops::{Caller, parse_params, resolve_identified, review, review_facts};
use crate::presence;
use crate::server::Shared;
use crate::session::APP_PRINCIPAL_ID;
use crate::writes::{self, Expect, Point, Refusal, Removal, Target};

/// The crash points of the `archive` transaction, in `spec/storage/crash-points.json`'s words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchivePoint {
    /// The tombstone, the kept revision and any revocation were committed; the file is in place.
    AfterCommit,
    /// The file was removed; the catalogue was not scanned again.
    AfterRemoval,
}

impl ArchivePoint {
    pub const ALL: [Self; 2] = [Self::AfterCommit, Self::AfterRemoval];

    /// The registry's name for the point.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AfterCommit => "archive.after_commit",
            Self::AfterRemoval => "archive.after_removal",
        }
    }
}

/// The crash points of the `restore` transaction, in `spec/storage/crash-points.json`'s words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestorePoint {
    /// The file is in place; the tombstone is not restored.
    AfterLink,
    /// The commit returned.
    AfterCommit,
}

impl RestorePoint {
    pub const ALL: [Self; 2] = [Self::AfterLink, Self::AfterCommit];

    /// The registry's name for the point.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AfterLink => "restore.after_link",
            Self::AfterCommit => "restore.after_commit",
        }
    }
}

/// Why an archive or a restore stopped.
#[derive(Debug)]
pub enum Stopped {
    /// The file system refused, before anything was committed or after, as the step says.
    File(Refusal),
    /// The store refused a commit; nothing of that commit was written.
    Store(StoreError),
    /// The process died at this point of the archive, as the caller's `crash` asked.
    ArchiveCrashed(ArchivePoint),
    /// The process died at this point of the restore, as the caller's `crash` asked.
    RestoreCrashed(RestorePoint),
    /// A principal's archive found an approval in force in the hold of its commit, so nothing
    /// was committed.
    Approved,
}

/// Who archives, which decides what the commit holds (`spec/storage/transactions.md`,
/// `archive`).
#[derive(Debug, Clone)]
pub enum ArchiveBy {
    /// The person's `decision.archive_command`: a `revocation` of the approval in force, if any.
    Person,
    /// A principal's `proposal.archive`: the deduplication row with the operation's result, and
    /// never a record, so an approval in force refuses it.
    Proposal {
        request: Submission,
        result_json: String,
    },
}

/// What an archive commits and which file it removes. The archive's revision is the file's
/// bytes as the checks read them.
#[derive(Debug, Clone)]
pub struct ArchivePlan {
    pub target: Target,
    pub archive: Archive,
    pub by: ArchiveBy,
    pub now_ms: i64,
}

/// What an archive did.
#[derive(Debug, Clone, PartialEq)]
pub struct Archived {
    /// The appended revocation, when there was an approval in force.
    pub record: Option<ChainRecord>,
    pub removal: Removal,
}

/// Steps 2 and 3 of the `archive` transaction: the commit, then the removal of the file while
/// it still holds the archived revision. The approval in force, if any, is read from the chain
/// in the same hold on the store as the commit, so no admission appended meanwhile escapes the
/// revocation, or, for a principal's archive, is archived without one. `after_commit` runs in that hold too, which is where the runtime ends the
/// confirmations the revocation made unusable.
pub fn archive_file(
    store: &Mutex<Store>,
    plan: &ArchivePlan,
    after_commit: &mut dyn FnMut(&mut Store),
    crash: &mut dyn FnMut(ArchivePoint) -> bool,
) -> Result<Archived, Stopped> {
    let record = {
        let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
        let records = store.records().map_err(Stopped::Store)?;
        let revocation = revocation_in_force(&records, &plan.archive.tombstone.command_id)
            .map(|(_, payload)| payload);
        let record = match &plan.by {
            ArchiveBy::Person => store
                .archive_command(
                    &plan.archive,
                    revocation,
                    plan.now_ms,
                    &mut |_: AppendPoint| false,
                )
                .map_err(Stopped::Store)?,
            ArchiveBy::Proposal { .. } if revocation.is_some() => return Err(Stopped::Approved),
            ArchiveBy::Proposal {
                request,
                result_json,
            } => {
                store
                    .archive_proposal(&plan.archive, request, result_json)
                    .map_err(Stopped::Store)?;
                None
            }
        };
        after_commit(&mut store);
        record
    };
    if crash(ArchivePoint::AfterCommit) {
        return Err(Stopped::ArchiveCrashed(ArchivePoint::AfterCommit));
    }
    let removal = writes::remove(&plan.target, &plan.archive.tombstone.full_file_revision)
        .map_err(Stopped::File)?;
    if crash(ArchivePoint::AfterRemoval) {
        return Err(Stopped::ArchiveCrashed(ArchivePoint::AfterRemoval));
    }
    Ok(Archived { record, removal })
}

/// What a restore writes, and the tombstone it marks restored. `row` is the catalogue row of the
/// file as the scan classifies it; its file identity is filled in from the file put in place.
#[derive(Debug, Clone)]
pub struct RestorePlan {
    pub target: Target,
    pub bytes: Vec<u8>,
    pub command_id: String,
    pub archived_at: i64,
    pub row: CatalogueRow,
    /// The presence challenge the restore's commit consumes, which a restore appends no record
    /// to consume (`spec/policy/presence.md`).
    pub challenge: Option<String>,
    pub now_ms: i64,
}

/// Steps 2 and 3 of the `restore` transaction: the file linked into place where nothing is,
/// then the tombstone marked restored with the path's catalogue row.
pub fn restore_file(
    store: &Mutex<Store>,
    plan: &RestorePlan,
    crash: &mut dyn FnMut(RestorePoint) -> bool,
) -> Result<FileIdentity, Stopped> {
    let placed = writes::place(
        store,
        &plan.target,
        &Expect::Absent,
        &plan.bytes,
        &plan.command_id,
        plan.now_ms,
        &mut |_: Point| false,
    )
    .map_err(Stopped::File)?;
    if crash(RestorePoint::AfterLink) {
        return Err(Stopped::RestoreCrashed(RestorePoint::AfterLink));
    }
    let mut row = plan.row.clone();
    let column = |value: u64| i64::try_from(value).ok();
    row.file_device = column(placed.device);
    row.file_inode = column(placed.inode);
    row.file_size = column(placed.size);
    store
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .record_restore(
            &plan.command_id,
            plan.archived_at,
            &row,
            plan.challenge.as_deref(),
            plan.now_ms,
        )
        .map_err(Stopped::Store)?;
    if crash(RestorePoint::AfterCommit) {
        return Err(Stopped::RestoreCrashed(RestorePoint::AfterCommit));
    }
    Ok(placed)
}

fn command_not_found(command_id: &str) -> Box<ProtocolError> {
    error::error(
        "command_not_found",
        format!("No command has the ID {command_id}."),
        Some("/params/command_id"),
        json!({"reference": command_id}),
    )
}

/// The command must be one the catalogue lists, in any state.
pub(crate) fn listed(shared: &Shared, command_id: &str) -> Result<(), Box<ProtocolError>> {
    if shared.catalogue().by_id(command_id).is_empty() {
        return Err(command_not_found(command_id));
    }
    Ok(())
}

/// `decision.disable_command`: a `command_disable` with the person's value.
pub(crate) async fn disable(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionDisableCommandParams = parse_params(params)?;
    listed(shared, &params.command_id)?;
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let result = shared
        .with_store(move |store| {
            let payload = disable_payload(&DisableCommandDecision {
                command_id: params.command_id.clone(),
                disabled: params.disabled,
            });
            // Enabling widens reach again, so it carries presence whatever was in force
            // (`enabling_command`, `spec/policy/presence.md`) unless the chain's
            // `presence.enable_or_restore` turned that off; disabling carries none unless
            // `presence.also_ask_for` lists it.
            let fingerprint = presence::decisions_fingerprint(std::slice::from_ref(&payload));
            let required = if params.disabled {
                crate::presence_settings::asked(store, PresenceDecision::Disable)?
            } else {
                presence::requires_presence(PayloadKind::CommandDisable, true)
                    && crate::presence_settings::asked(store, PresenceDecision::EnableOrRestore)?
            };
            let challenge = checked_presence(
                &owner,
                store,
                required,
                params.presence.as_ref(),
                &fingerprint,
                now,
            )?;
            let record = store
                .append_decision(vec![payload], &[], challenge.as_deref(), now)
                .map_err(store_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            invalidate_after(&owner, store, now);
            if params.disabled {
                cancel_running(&owner, store, &params.command_id, now);
            }
            Ok::<_, Box<ProtocolError>>(DecisionDisableCommandResult {
                seq: record.seq,
                recorded_at: record.recorded_at,
                command_id: params.command_id,
                disabled: params.disabled,
            })
        })
        .await
        .map_err(internal)??;
    to_map(&result)
}

/// Cancels the command's active runs after a disable or an archive of the person's committed, in
/// the same hold on the store, while `runs.disable_cancels_running` is on
/// (`spec/policy/decisions.md`, `decision.disable_command`). Each is cancelled as `run.cancel`
/// cancels it. A run with a cancellation already recorded is left to it, so a stopping flow's
/// clean-up step goes on. The decision stands whatever a cancellation meets: a failure is logged
/// and the other runs are still cancelled.
fn cancel_running(shared: &Shared, store: &mut Store, command_id: &str, now: i64) {
    if !shared.settings.disable_cancels_running() {
        return;
    }
    let failed = |error: &StoreError| {
        eprintln!("overcoil-runtime: cancelling the runs of {command_id} failed: {error}");
        shared.log.failed(crate::runtime_log::Failure::RunRecord(
            crate::runtime_log::RunPart::End,
        ));
    };
    let active = match store.uncancelled_runs(command_id) {
        Ok(active) => active,
        Err(error) => return failed(&error),
    };
    for run_id in active {
        if let Err(error) = crate::executor::cancel(shared, store, &run_id, APP_PRINCIPAL_ID, now) {
            failed(&error);
        }
    }
}

/// The `command_disable` a disable or an enable appends, which its challenge answers.
pub(crate) fn disable_payload(decision: &DisableCommandDecision) -> Payload {
    Payload::CommandDisable(CommandDisable {
        command_id: decision.command_id.clone(),
        disabled: decision.disabled,
    })
}

/// `decision.command_settings`: a `command_settings` record with the person's choice. The
/// executor then looks at the queue again, since a run waiting behind another may no longer.
pub(crate) async fn settings(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionCommandSettingsParams = parse_params(params)?;
    listed(shared, &params.command_id)?;
    let now = shared.now_ms();
    let result = shared
        .with_store(move |store| {
            let payload = Payload::CommandSettings(CommandSettings {
                allow_parallel_runs: params.allow_parallel_runs,
                command_id: params.command_id.clone(),
            });
            let record = store
                .append_decision(vec![payload], &[], None, now)
                .map_err(store_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            Ok::<_, Box<ProtocolError>>(DecisionCommandSettingsResult {
                seq: record.seq,
                recorded_at: record.recorded_at,
                command_id: params.command_id,
                allow_parallel_runs: params.allow_parallel_runs,
            })
        })
        .await
        .map_err(internal)??;
    shared.executor.notify_one();
    to_map(&result)
}

/// The `revocation` of the command's approval in force, or none when it has none.
pub(crate) fn revocation_in_force(
    records: &[ChainRecord],
    command_id: &str,
) -> Option<(u64, Payload)> {
    let chain = ChainView::new(records);
    let current = chain.admission(command_id)?;
    let generation = current.payload.generation;
    if chain.admission_revoked(command_id, generation) {
        return None;
    }
    Some((
        generation,
        Payload::Revocation(Revocation {
            capability: None,
            command_id: Some(command_id.to_owned()),
            generation: Some(generation),
            output_folder_id: None,
            principal_id: None,
            root_id: None,
            running_flows: None,
            schedule_id: None,
            subject: RevocationSubject::Admission,
        }),
    ))
}

/// `decision.revoke_admission`: a `revocation` of the generation in force.
pub(crate) async fn revoke(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionRevokeAdmissionParams = parse_params(params)?;
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let result = shared
        .with_store(move |store| {
            let records = store.records().map_err(store_error)?;
            let Some((generation, payload)) = revocation_in_force(&records, &params.command_id)
            else {
                return Err(error::error(
                    "not_found",
                    "The command has no approval in force to revoke.",
                    Some("/params/command_id"),
                    json!({"resource": "admission"}),
                ));
            };
            let record = store
                .append_decision(vec![payload], &[], None, now)
                .map_err(store_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            invalidate_after(&owner, store, now);
            Ok::<_, Box<ProtocolError>>(DecisionRevokeAdmissionResult {
                seq: record.seq,
                recorded_at: record.recorded_at,
                command_id: params.command_id,
                generation,
            })
        })
        .await
        .map_err(internal)??;
    to_map(&result)
}

/// The error a refused file check answers with, `revision_field` naming the member a stale
/// revision is about.
pub(crate) fn file_refused(refusal: Refusal, revision_field: Option<&str>) -> Box<ProtocolError> {
    match refusal {
        Refusal::RootUnavailable(reason) => error::error(
            "command_unavailable",
            "The command\u{2019}s folder cannot be read now; nothing was changed.",
            None,
            json!({"reason": reason.as_str()}),
        ),
        Refusal::OutsideRoot => error::error(
            "path_outside_root",
            "The command\u{2019}s path leaves its folder through a symbolic link or a changed directory; nothing was changed.",
            None,
            json!({}),
        ),
        Refusal::Exists { revision } => error::error(
            "already_exists",
            "Something is already at the command\u{2019}s path; nothing was changed.",
            None,
            json!({"revision": revision}),
        ),
        Refusal::Conflict { current } => error::error(
            "revision_conflict",
            "The file is not at the revision the decision names; nothing was changed.",
            revision_field,
            json!({"current_revision": current}),
        ),
        Refusal::NotADirectory => error::error(
            "command_unavailable",
            "A directory on the command\u{2019}s path is not a directory; nothing was changed.",
            None,
            json!({"reason": "missing"}),
        ),
        Refusal::Io(detail) | Refusal::Store(detail) => internal(detail),
        Refusal::Crashed(point) => internal(point.as_str().to_owned()),
    }
}

fn stopped(stopped: Stopped) -> Box<ProtocolError> {
    match stopped {
        Stopped::File(refusal) => file_refused(refusal, None),
        Stopped::Store(error) => store_error(error),
        Stopped::ArchiveCrashed(point) => internal(point.as_str().to_owned()),
        Stopped::RestoreCrashed(point) => internal(point.as_str().to_owned()),
        Stopped::Approved => not_archivable("approved"),
    }
}

/// `not_archivable` with its reason (`spec/protocol/operations.md`, `proposal.archive`).
pub(crate) fn not_archivable(reason: &str) -> Box<ProtocolError> {
    let message = match reason {
        "approved" => {
            "The command has an approval in force; the person archives approved commands in the app."
        }
        _ => "Only a revision this client wrote can be archived here.",
    };
    error::error(
        "not_archivable",
        message,
        Some("/params/command"),
        json!({"reason": reason}),
    )
}

/// The one present entry that claims the ID: several are an identity conflict, and none is a
/// command whose file can't be reached now.
pub(crate) fn present_entry(
    entries: &[&Entry],
    command_id: &str,
    field: &str,
    reach: &Reach,
) -> Result<Entry, Box<ProtocolError>> {
    if entries.is_empty() {
        return Err(command_not_found(command_id));
    }
    let present: Vec<&&Entry> = entries.iter().filter(|entry| entry.is_present()).collect();
    match present.as_slice() {
        [entry] => Ok((**entry).clone()),
        [] => {
            let reason = match catalogue::root_availability(&entries[0].root, reach) {
                Availability::Unavailable(reason) => reason.as_str(),
                Availability::Available => "missing",
            };
            Err(error::error(
                "command_unavailable",
                "The command\u{2019}s file isn\u{2019}t in its folder.",
                Some(field),
                json!({"reason": reason}),
            ))
        }
        several => Err(error::error(
            "identity_conflict",
            "Two files claim the command\u{2019}s ID.",
            Some(field),
            json!({"sources": several.iter().map(|e| json!({"root": e.root.name, "path": e.path})).collect::<Vec<_>>()}),
        )),
    }
}

/// The review state the served catalogue and the store give the command now: its present entry,
/// or else the first entry that names it.
async fn review_state_now(
    shared: &Arc<Shared>,
    command_id: &str,
) -> Result<ReviewState, Box<ProtocolError>> {
    let (records, notes, archived, pins_changed) = review_facts(shared).await?;
    let chain = ChainView::new(&records);
    let catalogue = shared.catalogue();
    let entries = catalogue.by_id(command_id);
    let entry = entries
        .iter()
        .find(|entry| entry.is_present())
        .or_else(|| entries.first());
    Ok(entry
        .and_then(|entry| review(&chain, &notes, &archived, &pins_changed, entry).0)
        .unwrap_or(ReviewState::Archived))
}

/// `decision.archive_command`: the tombstone and any revocation, then the file removed.
pub(crate) async fn archive(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionArchiveCommandParams = parse_params(params)?;
    crate::proposals::check_revision(&params.full_file_revision, "/params/full_file_revision")?;
    let _writer = shared.writer.lock().await;
    let catalogue = shared.catalogue();
    let entry = present_entry(
        &catalogue.by_id(&params.command_id),
        &params.command_id,
        "/params/command_id",
        &shared.reach(),
    )?;
    let target = Target {
        root: entry.root.clone(),
        path: entry.path.clone(),
        reach: shared.reach(),
    };
    let expect = Expect::Revision(params.full_file_revision.clone());
    let bytes = writes::inspect(&target, &expect)
        .map_err(|refusal| file_refused(refusal, Some("/params/full_file_revision")))?
        .ok_or_else(|| internal("an archive that read no file".to_owned()))?;
    let now = shared.now_ms();
    let archive = Archive {
        revision: NewRevision {
            command_id: params.command_id.clone(),
            full_file_revision: params.full_file_revision.clone(),
            origin: RevisionOrigin::External,
            written_by: None,
            first_observed_at: now,
            source: bytes,
        },
        tombstone: Tombstone {
            command_id: params.command_id.clone(),
            archived_at: now,
            root_id: entry.root.root_id.clone(),
            path: entry.path.clone(),
            full_file_revision: params.full_file_revision.clone(),
            archived_by: Some(APP_PRINCIPAL_ID.to_owned()),
            restored_at: None,
        },
    };
    crate::presence_settings::consume_when_asked(
        shared,
        PresenceDecision::Archive,
        params.presence.clone(),
        crate::presence::asked_fingerprint(
            "archive_command",
            &overcoil_protocol::decisions::ArchiveCommandDecision {
                command_id: params.command_id.clone(),
                full_file_revision: params.full_file_revision.clone(),
            },
        ),
    )
    .await?;
    let command_id = params.command_id.clone();
    let plan = ArchivePlan {
        target,
        archive,
        by: ArchiveBy::Person,
        now_ms: now,
    };
    let owner = Arc::clone(shared);
    let archived = tokio::task::spawn_blocking(move || {
        archive_file(
            &owner.store,
            &plan,
            &mut |store| {
                owner.observe_integrity(store);
                invalidate_after(&owner, store, now);
                cancel_running(&owner, store, &plan.archive.tombstone.command_id, now);
            },
            &mut |_| false,
        )
    })
    .await
    .map_err(|e| internal(format!("archive task: {e}")))?
    .map_err(stopped)?;
    if archived.removal == Removal::Left {
        eprintln!(
            "overcoil-runtime: the archived file of {command_id} changed before it was removed, so it stays"
        );
    }
    remove_bundle(shared, &command_id).await;
    // The writer is held, as a refresh needs.
    crate::catalogue::refresh(shared, now).await;
    let result = DecisionArchiveCommandResult {
        command_id: params.command_id.clone(),
        full_file_revision: params.full_file_revision,
        archived_at: to_time(now),
        seq: archived.record.map(|record| record.seq),
        review_state: review_state_now(shared, &params.command_id).await?,
    };
    to_map(&result)
}

/// Removes an archived command's own bundle and the privacy records macOS keeps for it, so a
/// restored command starts with no grant (`spec/storage/layout.md`, decision 0028). A removal
/// that fails leaves the bundle waiting, and the command's runs without approval need approval
/// until a later attempt succeeds.
async fn remove_bundle(shared: &Arc<Shared>, command_id: &str) {
    let Some(starter) = shared.unapproved.clone() else {
        return;
    };
    let id = command_id.to_owned();
    match tokio::task::spawn_blocking(move || starter.remove_bundle(&id)).await {
        Ok(Ok(())) => return,
        Ok(Err(error)) => eprintln!(
            "overcoil-runtime: the privacy records of {command_id}\u{2019}s bundle couldn\u{2019}t be removed yet: {error}"
        ),
        Err(error) => eprintln!("overcoil-runtime: removing {command_id}\u{2019}s bundle: {error}"),
    }
    shared
        .log
        .failed(crate::runtime_log::Failure::UnapprovedBundle(
            crate::runtime_log::UnapprovedBundle::ArchivedRecords,
        ));
}

/// `proposal.archive` (`spec/protocol/operations.md`): the principal's own unapproved proposal
/// archived through the `archive` transaction, with the principal as the tombstone's
/// `archived_by`, its deduplication row in the same commit, and no record. The caller holds
/// [`Shared::writer`] and has found no earlier submission under the request ID.
pub(crate) async fn archive_proposal(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
    submission: Submission,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: ProposalArchiveParams = parse_params(params)?;
    crate::proposals::check_revision(&params.expected_revision, "/params/expected_revision")?;
    let catalogue = shared.catalogue();
    let (named, _) = resolve_identified(caller, &catalogue, &params.command)?;
    let command_id = named.id.clone().unwrap_or_default();
    let entry = present_entry(
        &catalogue.by_id(&command_id),
        &command_id,
        "/params/command",
        &shared.reach(),
    )?;
    crate::proposals::writable(caller, &entry.root)?;
    let target = Target {
        root: entry.root.clone(),
        path: entry.path.clone(),
        reach: shared.reach(),
    };
    let revision = params.expected_revision.clone();
    let bytes = writes::inspect(&target, &Expect::Revision(revision.clone()))
        .map_err(|refusal| file_refused(refusal, Some("/params/expected_revision")))?
        .ok_or_else(|| internal("an archive that read no file".to_owned()))?;
    let principal_id = caller.principal.principal_id.clone();
    let (lookup_id, lookup_revision, owner_id) =
        (command_id.clone(), revision.clone(), principal_id.clone());
    let (owned, approved) = shared
        .with_store(move |store| {
            let owned = store.revisions(&lookup_id)?.iter().any(|row| {
                row.full_file_revision == lookup_revision
                    && row.origin != RevisionOrigin::External
                    && row.written_by.as_deref() == Some(owner_id.as_str())
            });
            let approved = revocation_in_force(&store.records()?, &lookup_id).is_some();
            Ok::<_, StoreError>((owned, approved))
        })
        .await
        .map_err(internal)?
        .map_err(store_error)?;
    if !owned {
        return Err(not_archivable("not_owner"));
    }
    if approved {
        return Err(not_archivable("approved"));
    }
    let now = shared.now_ms();
    let result = to_map(&ProposalArchiveResult {
        command_id: command_id.clone(),
        archived: true,
        tombstone_revision: revision.clone(),
    })?;
    let plan = ArchivePlan {
        target,
        archive: Archive {
            revision: NewRevision {
                command_id: command_id.clone(),
                full_file_revision: revision.clone(),
                origin: RevisionOrigin::External,
                written_by: None,
                first_observed_at: now,
                source: bytes,
            },
            tombstone: Tombstone {
                command_id: command_id.clone(),
                archived_at: now,
                root_id: entry.root.root_id.clone(),
                path: entry.path.clone(),
                full_file_revision: revision,
                archived_by: Some(principal_id),
                restored_at: None,
            },
        },
        by: ArchiveBy::Proposal {
            request: Submission {
                submitted_at: now,
                ..submission
            },
            result_json: Value::Object(result.clone()).to_string(),
        },
        now_ms: now,
    };
    let owner = Arc::clone(shared);
    let archived = tokio::task::spawn_blocking(move || {
        archive_file(
            &owner.store,
            &plan,
            &mut |store| owner.observe_integrity(store),
            &mut |_| false,
        )
    })
    .await
    .map_err(|e| internal(format!("archive task: {e}")))?
    .map_err(stopped)?;
    if archived.removal == Removal::Left {
        eprintln!(
            "overcoil-runtime: the archived file of {command_id} changed before it was removed, so it stays"
        );
    }
    remove_bundle(shared, &command_id).await;
    // The writer is held, as a refresh needs.
    crate::catalogue::refresh(shared, now).await;
    Ok(result)
}

/// `decision.restore_command`: the latest tombstone's revision written back where it was.
pub(crate) async fn restore(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionRestoreCommandParams = parse_params(params)?;
    let _writer = shared.writer.lock().await;
    let now = shared.now_ms();
    let mut plan = prepare_restore(shared, &params.command_id, now).await?;
    // A restored file that uses nothing Overcoil adds runs at once without approval, so every
    // restore carries presence unless the chain's `presence.enable_or_restore` turned that off,
    // checked once the file's place is known and before anything is written; the commit that
    // marks the tombstone restored consumes the challenge.
    let fingerprint = presence::restore_fingerprint(&params.command_id);
    let assertion = params.presence.clone();
    let owner = Arc::clone(shared);
    plan.challenge = shared
        .with_store(move |store| {
            let required =
                crate::presence_settings::asked(store, PresenceDecision::EnableOrRestore)?;
            checked_presence(
                &owner,
                store,
                required,
                assertion.as_ref(),
                &fingerprint,
                now,
            )
        })
        .await
        .map_err(internal)??;
    let target = plan.target.clone();
    let revision = full_file_revision(&plan.bytes);
    let owner = Arc::clone(shared);
    tokio::task::spawn_blocking(move || restore_file(&owner.store, &plan, &mut |_| false))
        .await
        .map_err(|e| internal(format!("restore task: {e}")))?
        .map_err(stopped)?;
    // The writer is held, as a refresh needs.
    crate::catalogue::refresh(shared, now).await;
    let result = DecisionRestoreCommandResult {
        command_id: params.command_id.clone(),
        source: Source {
            root: target.root.name.clone(),
            path: target.path.clone(),
        },
        full_file_revision: revision,
        restored_at: to_time(now),
        review_state: review_state_now(shared, &params.command_id).await?,
    };
    to_map(&result)
}

/// Every check of `decision.restore_command` but presence, in the order of
/// `spec/policy/decisions.md`: the archive, where it goes and what is written. The answer is the
/// restore it would make now, with no challenge; the caller holds [`Shared::writer`] when it
/// goes on to make it.
pub(crate) async fn prepare_restore(
    shared: &Arc<Shared>,
    command_id: &str,
    now: i64,
) -> Result<RestorePlan, Box<ProtocolError>> {
    let params = RestoreCommandDecision {
        command_id: command_id.to_owned(),
    };
    let command_id = params.command_id.clone();
    let tombstone = shared
        .with_store(move |store| store.latest_tombstone(&command_id))
        .await
        .map_err(internal)?
        .map_err(store_error)?
        .filter(|tombstone| tombstone.restored_at.is_none())
        .ok_or_else(|| {
            error::error(
                "not_found",
                "The command has no archive to restore.",
                Some("/params/command_id"),
                json!({"resource": "archive"}),
            )
        })?;
    let catalogue = shared.catalogue();
    if let Some(present) = catalogue
        .by_id(&params.command_id)
        .into_iter()
        .find(|entry| entry.is_present())
    {
        return Err(error::error(
            "already_exists",
            "A file in a folder claims the command again, so there is nothing to restore.",
            Some("/params/command_id"),
            json!({"revision": present.full_file_revision}),
        ));
    }
    let root = shared
        .roots
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|registered| registered.root.root_id == tombstone.root_id)
        .map(|registered| registered.root.clone())
        .ok_or_else(|| {
            error::error(
                "not_found",
                "The folder the command was archived from is no longer registered.",
                Some("/params/command_id"),
                json!({"resource": "root"}),
            )
        })?;
    let (id, revision) = (
        tombstone.command_id.clone(),
        tombstone.full_file_revision.clone(),
    );
    let bytes = shared
        .with_store(move |store| store.revision_source(&id, &revision))
        .await
        .map_err(internal)?
        .map_err(store_error)?
        .flatten()
        .ok_or_else(|| internal("a tombstone whose revision has no bytes".to_owned()))?;
    let target = Target {
        root,
        path: tombstone.path.clone(),
        reach: shared.reach(),
    };
    let entry = scan::classify(
        target.root.clone(),
        target.path.clone(),
        target.root.path.join(&target.path),
        bytes.clone(),
        None,
    );
    if let Some(name) = entry.name.as_deref() {
        let taken = catalogue.entries.iter().find(|known| {
            known.root.root_id == target.root.root_id
                && known.path != target.path
                && known.is_present()
                && known.name.as_deref() == Some(name)
        });
        if let Some(taken) = taken {
            return Err(error::error(
                "already_exists",
                "Another command in the folder has the archived command\u{2019}s name; nothing was written.",
                Some("/params/command_id"),
                json!({"revision": taken.full_file_revision}),
            ));
        }
    }
    writes::inspect(&target, &Expect::Absent).map_err(|refusal| file_refused(refusal, None))?;
    Ok(RestorePlan {
        target,
        bytes,
        command_id: params.command_id.clone(),
        archived_at: tombstone.archived_at,
        row: row_from_entry(&entry, now),
        challenge: None,
        now_ms: now,
    })
}
