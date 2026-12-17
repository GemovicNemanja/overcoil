//! `decision.set_schedule_timing` (`spec/policy/decisions.md`, `decision.set_schedule_timing`;
//! decision 0036): the Schedules window changes when one schedule of a command's file is due.
//!
//! The runtime rewrites that entry's `timing` in the present file as a managed edit and changes
//! no other byte, and the person's one Touch ID approves exactly the version it writes: the
//! approval in force repeated at the next generation for the written file, which is the
//! admission a `decision.admit` of that file would append with the same choices. Whatever would
//! make it anything else refuses it: a file the approval in force doesn't cover, an approval
//! recorded under an earlier run policy or narrowed by a `run_policy` record, saved examples that
//! failed on the written file, and every rule a version's approval applies to the schedules its
//! file holds. The flows the decision names are re-acknowledged as `decision.admit` re-acknowledges
//! them; every other flow that pins the command goes back to review.

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError};

use serde_json::{Map, Value, json};

use overcoil_catalogue::{Catalogue, Composition, Entry, scan};
use overcoil_format::schedule::ScheduleEntry;
use overcoil_format::{Document, Severity, parse_document};
use overcoil_protocol::decisions::{
    DecisionChallengeResult, DecisionSetScheduleTimingParams, DecisionSetScheduleTimingResult,
    Readmission, Readmitted, SetScheduleTimingDecision,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::CatalogueState;
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceChallenge};
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::chain::{ChainRecord, ChallengeRow, StoreError};
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;
use overcoil_store::policy::{Admission, Payload, PayloadKind};
use overcoil_store::profiles::ProfileRow;
use overcoil_store::schedules::{ScheduleRow, ScheduleWrite, row_state};

use crate::catalogue::row_from_entry;
use crate::chain::ChainView;
use crate::composite::carry::Appended;
use crate::composite::decide::{self, Deciding, Group};
use crate::decisions::{
    ExamplesSeen, checked_presence, examples_basis, internal, invalid, invalidate_after,
    recorded_policy, store_error, to_map,
};
use crate::error;
use crate::lifecycle::{file_refused, present_entry};
use crate::occurrences;
use crate::ops::parse_params;
use crate::presence;
use crate::schedules::Refusal;
use crate::server::Shared;
use crate::session::APP_PRINCIPAL_ID;
use crate::writes::{self, Expect, Point, Target};

/// What the edit does to the command's file: the file it reads, which the approval in force
/// must cover, and the bytes it leaves.
struct Edit {
    /// The command's present file as the catalogue serves it.
    entry: Entry,
    target: Target,
    /// The full-file revision the window read.
    current: String,
    /// The file's run setting in force, which the edit leaves as it is.
    run_setting: overcoil_format::RunSetting,
    /// The edited bytes, their full-file revision and the file they make, as the catalogue will
    /// list it.
    bytes: Vec<u8>,
    revision: String,
    written: Entry,
}

/// What the decision appends, and what it does to the schedules the written file holds.
struct Plan {
    admission: Admission,
    scheduled: Vec<ScheduleWrite>,
    reacknowledged: Vec<Group>,
}

impl Plan {
    /// Every record appended, in order, which one assertion covers: the admission, then each
    /// flow's.
    fn payloads(&self) -> Vec<Payload> {
        let mut payloads = vec![Payload::Admission(self.admission.clone())];
        payloads.extend(self.reacknowledged.iter().map(Group::payload));
        payloads
    }
}

/// Refuses a timing a schedule's entry couldn't hold before anything else is read: the schedule
/// schema's shape, then the two rules it can't hold, a time zone the tz database knows and a
/// `once` timing outside a gap (`spec/scheduling/schedules.md`), at the member at fault under
/// `at`, the decision's pointer.
pub(crate) fn checked_timing(decision: Option<&Value>, at: &str) -> Result<(), Box<ProtocolError>> {
    let Some(timing) = decision.and_then(|decision| decision.get("timing")) else {
        // A decision with no timing is left for its parameters to refuse.
        return Ok(());
    };
    occurrences::check_timing(Some(timing))
        .map(|_| ())
        .map_err(|refusal| invalid(&format!("{at}{}", refusal.field), &refusal.message))
}

/// The schedule the decision names: one listed, in its command's file, of the command named.
fn scheduled(
    store: &Store,
    decision: &SetScheduleTimingDecision,
    at: &str,
) -> Result<ScheduleRow, Box<ProtocolError>> {
    let field = format!("{at}/schedule_id");
    let row = store
        .schedule(&decision.schedule_id)
        .map_err(store_error)?
        .filter(|row| row.state != row_state::REMOVED && row.state != row_state::PROPOSED)
        .ok_or_else(|| {
            error::error(
                "not_found",
                "No schedule has that ID.",
                Some(&field),
                json!({"resource": "schedule"}),
            )
        })?;
    if row.command_id != decision.command_id {
        return Err(invalid(&field, "The schedule belongs to another command."));
    }
    if row.position.is_none() {
        return Err(invalid(
            &field,
            "Only a schedule its command\u{2019}s file holds has a timing to change.",
        ));
    }
    Ok(row)
}

/// The entries of a file's `schedule`, in written order.
fn entries_of(document: &Document) -> Vec<ScheduleEntry> {
    match document {
        Document::V1(command) => command.frontmatter.schedule.clone(),
        Document::V2(command) => command.frontmatter.schedule.clone(),
    }
    .unwrap_or_default()
}

/// Every check of the decision before the approval question, in the order of
/// `spec/policy/decisions.md`: the file, reached as an archive reaches it, then the edit. `at`
/// is the decision's pointer.
fn edit(
    shared: &Shared,
    catalogue: &Catalogue,
    decision: &SetScheduleTimingDecision,
    row: &ScheduleRow,
    at: &str,
) -> Result<Edit, Box<ProtocolError>> {
    let revision_field = format!("{at}/expected_revision");
    crate::proposals::check_revision(&decision.expected_revision, &revision_field)?;
    let entry = present_entry(
        &catalogue.by_id(&decision.command_id),
        &decision.command_id,
        &format!("{at}/command_id"),
        &shared.reach(),
    )?;
    let target = Target {
        root: entry.root.clone(),
        path: entry.path.clone(),
        reach: shared.reach(),
    };
    let bytes = writes::inspect(
        &target,
        &Expect::Revision(decision.expected_revision.clone()),
    )
    .map_err(|refusal| file_refused(refusal, Some(&revision_field)))?
    .ok_or_else(|| internal("a timing edit that read no file".to_owned()))?;
    // The approval in force is judged against the file the catalogue serves, so it must be the
    // one read.
    if entry.full_file_revision.as_deref() != Some(decision.expected_revision.as_str()) {
        return Err(file_refused(
            writes::Refusal::Conflict {
                current: entry.full_file_revision.clone(),
            },
            Some(&revision_field),
        ));
    }
    let document = parse_document(&bytes).document.ok_or_else(|| {
        error::error(
            "command_invalid",
            "The command\u{2019}s current source fails validation.",
            Some(&format!("{at}/command_id")),
            json!({}),
        )
    })?;
    let position = row
        .position
        .and_then(|position| usize::try_from(position).ok())
        .ok_or_else(|| internal("a schedule of the file with no position".to_owned()))?;
    // An approved file holds an entry at every position its schedules have, so one that doesn't
    // isn't the version they were approved with.
    let held = entries_of(&document);
    let Some(scheduled) = held.get(position) else {
        return Err(Refusal::Schedule("file_changed").error());
    };
    let timing_field = format!("{at}/timing");
    if scheduled.timing == decision.timing {
        return Err(invalid(
            &timing_field,
            "The schedule already has this timing.",
        ));
    }
    let timing = serde_json::to_value(&decision.timing)
        .map_err(|e| internal(format!("writing the timing failed: {e}")))?;
    let edited = overcoil_format::set_schedule_timing(&bytes, position, &timing)
        .map_err(|e| internal(format!("rewriting the timing failed: {e}")))?;
    let parsed = parse_document(&edited);
    let Some(changed) = parsed.document else {
        let first = parsed
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.severity == Severity::Error)
            .and_then(|diagnostic| diagnostic.message.clone())
            .unwrap_or_default();
        return Err(invalid(
            &timing_field,
            &format!("The new timing leaves the file invalid: {first}"),
        ));
    };
    if !only_the_timing(&document, &changed, position, &decision.timing) {
        return Err(internal(
            "the rewritten timing changed more than the timing".to_owned(),
        ));
    }
    let revision = overcoil_format::full_file_revision(&edited);
    let written = scan::classify(
        target.root.clone(),
        target.path.clone(),
        target.root.path.join(&target.path),
        edited.clone(),
        None,
    );
    if written.state != CatalogueState::Valid {
        return Err(internal(
            "the rewritten timing doesn\u{2019}t classify valid".to_owned(),
        ));
    }
    Ok(Edit {
        entry,
        target,
        current: decision.expected_revision.clone(),
        run_setting: document.run_setting(),
        bytes: edited,
        revision,
        written,
    })
}

/// Whether the edited document differs from the one read only in the timing of the entry at
/// `position`, which is `timing`: the canonical forms agree once that timing is put back, and
/// the parameter-schema digest and the buttons are the same.
fn only_the_timing(
    before: &Document,
    after: &Document,
    position: usize,
    timing: &overcoil_protocol::scheduling::Timing,
) -> bool {
    let read = |document: &Document| serde_json::from_slice::<Value>(&document.canonical_bytes());
    let (Ok(mut before_form), Ok(after_form)) = (read(before), read(after)) else {
        return false;
    };
    let pointer = format!("/schedule/{position}/timing");
    let (Some(slot), Some(written)) = (
        before_form.pointer_mut(&pointer),
        after_form.pointer(&pointer),
    ) else {
        return false;
    };
    *slot = written.clone();
    before_form == after_form
        && before.schema_digest() == after.schema_digest()
        && before.buttons() == after.buttons()
        && entries_of(after).get(position).map(|entry| &entry.timing) == Some(timing)
}

/// The catalogue as it will be once the edited file is written: the command's entry replaced
/// by the written one, every other entry as it is.
fn prospective(catalogue: &Catalogue, edit: &Edit) -> Catalogue {
    Catalogue {
        roots: catalogue.roots.clone(),
        entries: catalogue
            .entries
            .iter()
            .map(|entry| {
                if entry.root.name == edit.entry.root.name && entry.path == edit.entry.path {
                    edit.written.clone()
                } else {
                    entry.clone()
                }
            })
            .collect(),
    }
}

/// What the decision appends, checked in the order of `spec/policy/decisions.md` after the
/// edit: the approval in force covers the file read, it records the file's run setting and
/// nothing narrows it, the saved examples didn't fail on the written file, every entry of the
/// written file meets the rules a version's approval applies to its schedules, and each flow the
/// decision names can be re-acknowledged.
#[expect(
    clippy::too_many_arguments,
    reason = "the facts one hold on the store reads"
)]
fn plan(
    shared: &Shared,
    store: &Store,
    records: &[ChainRecord],
    rows: &[ProfileRow],
    examples: &BTreeMap<String, Option<String>>,
    edit: &Edit,
    decision: &SetScheduleTimingDecision,
    at: &str,
    now: i64,
) -> Result<Plan, Box<ProtocolError>> {
    let catalogue = shared.catalogue();
    let chain = ChainView::new(records);
    let Some(in_force) = chain.admission_in_force(&decision.command_id) else {
        return Err(Refusal::Schedule("generation_not_current").error());
    };
    if !crate::buttons::covered(shared, store, &catalogue, records, rows, &edit.entry) {
        return Err(Refusal::Schedule("file_changed").error());
    }
    // The admission repeats the approval in force, so it must be the one an approval of the
    // written file records: a policy carried over from before the run setting, or narrowed by
    // a `run_policy` record, is the version's own review to change.
    let (policy, scope) = recorded_policy(edit.run_setting).ok_or_else(|| {
        internal(format!(
            "policies.json records no policy for the run setting {}",
            edit.run_setting
        ))
    })?;
    let in_force = in_force.payload;
    if in_force.policy != policy
        || in_force.scope != scope
        || in_force.target.is_some()
        || chain
            .run_policy(&decision.command_id, in_force.generation)
            .is_some()
    {
        return Err(Refusal::Schedule("approval_differs").error());
    }
    let (Some(executable_digest), Some(schema_digest)) = (
        edit.written.executable_digest.clone(),
        edit.written.schema_digest.clone(),
    ) else {
        return Err(internal("the written file has no digests".to_owned()));
    };
    let after = prospective(&catalogue, edit);
    let seen = ExamplesSeen::read(
        store,
        &decision.command_id,
        examples.get(&decision.command_id).cloned().flatten(),
    )?;
    // An override is made only in the version's own review.
    let examples_held = examples_basis(
        "",
        &after,
        &executable_digest,
        &seen,
        false,
        crate::decisions::override_needed(records, &decision.command_id),
    )
    .map_err(|mut refusal| {
        refusal.field = None;
        refusal
    })?;
    let buttons = edit
        .written
        .command
        .as_ref()
        .map(|command| command.frontmatter.buttons())
        .or_else(|| {
            edit.written
                .version_2
                .as_ref()
                .map(|command| command.frontmatter.buttons())
        })
        .unwrap_or_default();
    let admission = Admission {
        generation: in_force.generation + 1,
        executable_digest,
        schema_digest,
        full_file_revision: edit.revision.clone(),
        buttons: Admission::buttons_of(buttons),
        examples: examples_held,
        ..in_force
    };
    let scheduled = crate::schedules::approved_schedules(
        at,
        shared,
        &after,
        store,
        records,
        &admission,
        &edit.written,
        rows,
        now,
    )?;
    let composition = Composition::from_catalogue(&after);
    let ctx = Deciding {
        shared,
        store,
        catalogue: &after,
        composition: &composition,
        records,
        rows,
        examples,
        key: shared.commitment_key(),
        now,
    };
    let mut appended = vec![Appended::Head(decision.command_id.clone())];
    for (position, named) in decision.reacknowledge.iter().enumerate() {
        appended.push(Appended::Named {
            command_id: named.command_id.clone(),
            field: format!("{at}/reacknowledge/{position}"),
        });
    }
    let mut pending = vec![Payload::Admission(admission.clone())];
    let reacknowledged = decide::reacknowledge(&ctx, &appended, 1..appended.len(), &mut pending)?;
    Ok(Plan {
        admission,
        scheduled,
        reacknowledged,
    })
}

/// The examples revision of the command and of each flow the decision re-acknowledges, read
/// before the writer is held, as `decision.admit` reads them.
async fn examples_revisions(
    shared: &Shared,
    decision: &SetScheduleTimingDecision,
) -> BTreeMap<String, Option<String>> {
    ExamplesSeen::revisions(
        shared,
        std::iter::once(decision.command_id.as_str()).chain(
            decision
                .reacknowledge
                .iter()
                .map(|flow| flow.command_id.as_str()),
        ),
    )
    .await
}

/// The schedule the decision names, read in its own hold on the store.
async fn scheduled_row(
    shared: &Arc<Shared>,
    decision: &SetScheduleTimingDecision,
    at: &str,
) -> Result<ScheduleRow, Box<ProtocolError>> {
    let named = decision.clone();
    let at = at.to_owned();
    shared
        .with_store(move |store| scheduled(store, &named, &at))
        .await
        .map_err(internal)?
}

/// `decision.challenge` with `set_schedule_timing`: every check of the decision but presence,
/// then a challenge bound to the admission of the file as the edit writes it and the flows it
/// re-acknowledges.
pub(crate) async fn challenge(
    shared: &Arc<Shared>,
    decision: SetScheduleTimingDecision,
    value: String,
    now: i64,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let at = "/params/set_schedule_timing";
    let examples = examples_revisions(shared, &decision).await;
    let row = scheduled_row(shared, &decision, at).await?;
    let edit = edit(shared, &shared.catalogue(), &decision, &row, at)?;
    let owner = Arc::clone(shared);
    shared
        .with_store(move |store| {
            let records = store.records().map_err(store_error)?;
            let rows = store.profiles().map_err(store_error)?;
            let plan = plan(
                &owner, store, &records, &rows, &examples, &edit, &decision, at, now,
            )?;
            let fingerprint = presence::decisions_fingerprint(&plan.payloads());
            let expires_at = crate::presence_settings::challenge_expiry(store, now)?;
            store
                .issue_challenge(&ChallengeRow {
                    challenge: value.clone(),
                    decision_fingerprint: fingerprint.clone(),
                    issued_at: now,
                    expires_at,
                    consumed: false,
                    run_id: None,
                })
                .map_err(store_error)?;
            let reacknowledgments = plan
                .reacknowledged
                .iter()
                .map(|group| {
                    Ok::<_, Box<ProtocolError>>(Readmission {
                        payload: to_map(&group.payload())?,
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            to_map(&DecisionChallengeResult {
                challenge: PresenceChallenge {
                    presence_assertion: PRESENCE_ASSERTION_VERSION,
                    challenge: value,
                    decision_fingerprint: fingerprint,
                    issued_at: to_time(now),
                    expires_at: to_time(expires_at),
                },
                payload: Some(to_map(&Payload::Admission(plan.admission))?),
                readmissions: None,
                child_admissions: None,
                reacknowledgments: (!reacknowledgments.is_empty()).then_some(reacknowledgments),
                setting_changes: None,
            })
        })
        .await
        .map_err(internal)?
}

/// What the append committed: the decision's own admission and every other one, in order.
struct Committed {
    seq: u64,
    recorded_at: overcoil_protocol::Time,
    generation: u64,
    appended: Vec<Readmitted>,
}

/// `decision.set_schedule_timing`: the entry's `timing` rewritten, and the admission of the
/// written file appended with the changes to its schedules, under one presence assertion.
pub(crate) async fn set_schedule_timing(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let at = "/params";
    checked_timing(Some(&Value::Object(params.clone())), at)?;
    let params: DecisionSetScheduleTimingParams = parse_params(params)?;
    let decision = params.decision();
    let examples = examples_revisions(shared, &decision).await;
    let _writer = shared.writer.lock().await;
    // The decision changes a schedule: the scheduler is held, and what came due before it is
    // settled under the timing in force until then.
    let held = shared.scheduler.lock().await;
    crate::scheduler::evaluate_held(shared)
        .await
        .map_err(internal)?;
    let row = scheduled_row(shared, &decision, at).await?;
    let edit = edit(shared, &shared.catalogue(), &decision, &row, at)?;
    let now = shared.now_ms();
    // Every check and the presence check come before anything is written, so a refused
    // assertion leaves the file as it was.
    let owner = Arc::clone(shared);
    let named = decision.clone();
    let presence = params.presence.clone();
    let (edit, plan, challenge, fingerprint) = shared
        .with_store(move |store| {
            let records = store.records().map_err(store_error)?;
            let rows = store.profiles().map_err(store_error)?;
            let plan = plan(
                &owner, store, &records, &rows, &examples, &edit, &named, at, now,
            )?;
            let fingerprint = presence::decisions_fingerprint(&plan.payloads());
            let challenge = checked_presence(
                &owner,
                store,
                presence::requires_presence(PayloadKind::Admission, false)
                    && crate::presence_settings::asked(
                        store,
                        overcoil_protocol::presence::PresenceDecision::ApproveVersion,
                    )?,
                presence.as_ref(),
                &fingerprint,
                now,
            )?;
            Ok::<_, Box<ProtocolError>>((edit, plan, challenge, fingerprint))
        })
        .await
        .map_err(internal)??;
    // The file is written first, then the admission committed naming the written revision; a
    // commit that fails leaves a file that needs approval, which only narrows.
    write(shared, &edit, now).await?;
    let owner = Arc::clone(shared);
    let own = decision.command_id.clone();
    let committed = shared
        .with_store(move |store| {
            let records = store
                .append_admission_decision(
                    plan.payloads(),
                    &[],
                    &plan.scheduled,
                    challenge.as_deref(),
                    now,
                )
                .map_err(|error| match error {
                    StoreError::ScheduleChanged { .. } => {
                        Refusal::Schedule("state_mismatch").error()
                    }
                    other => store_error(other),
                })?;
            invalidate_after(&owner, store, now);
            // A schedule blocked for review no longer waits once its version is approved.
            owner.notified.clear(
                owner.notifier.as_ref(),
                &crate::notifications::blocked_item(&own),
            );
            let mut admissions = records
                .into_iter()
                .filter_map(|record| match record.payload {
                    Payload::Admission(admission) => {
                        Some((record.seq, record.recorded_at, admission))
                    }
                    _ => None,
                });
            let (seq, recorded_at, first) = admissions
                .next()
                .ok_or_else(|| internal("the append wrote no admission".to_owned()))?;
            Ok::<_, Box<ProtocolError>>(Committed {
                seq,
                recorded_at,
                generation: first.generation,
                appended: admissions
                    .map(|(seq, _, admission)| Readmitted {
                        command_id: admission.command_id,
                        seq,
                        generation: admission.generation,
                    })
                    .collect(),
            })
        })
        .await
        .map_err(internal)??;
    // The writer is held, as a refresh needs.
    crate::catalogue::refresh(shared, now).await;
    crate::scheduler::evaluate_held(shared)
        .await
        .map_err(internal)?;
    drop(held);
    shared.waiter.nudge();
    shared.executor.notify_one();
    let schedule = crate::scheduler::schedule_now(shared, &decision.schedule_id).await?;
    to_map(&DecisionSetScheduleTimingResult {
        command_id: decision.command_id,
        schedule_id: decision.schedule_id,
        full_file_revision: edit.revision,
        seq: committed.seq,
        recorded_at: committed.recorded_at,
        generation: committed.generation,
        decision_fingerprint: fingerprint,
        appended: (!committed.appended.is_empty()).then_some(committed.appended),
        schedule,
    })
}

/// The `write` transaction for the edited bytes: containment and the revision the window read,
/// the bytes put in place, then the written revision with the app principal as its writer and
/// the path's catalogue row (`spec/storage/transactions.md`, schedule timing).
async fn write(shared: &Arc<Shared>, edit: &Edit, now: i64) -> Result<(), Box<ProtocolError>> {
    let command_id = edit
        .entry
        .id
        .clone()
        .ok_or_else(|| internal("a timing edit for a file without an ID".to_owned()))?;
    let mut row = row_from_entry(&edit.written, now);
    let new_revision = NewRevision {
        command_id: command_id.clone(),
        full_file_revision: edit.revision.clone(),
        origin: RevisionOrigin::Managed,
        written_by: Some(APP_PRINCIPAL_ID.to_owned()),
        first_observed_at: now,
        source: edit.bytes.clone(),
    };
    let target = edit.target.clone();
    let expect = Expect::Revision(edit.current.clone());
    let bytes = edit.bytes.clone();
    let owner = Arc::clone(shared);
    tokio::task::spawn_blocking(move || {
        let placed = writes::place(
            &owner.store,
            &target,
            &expect,
            &bytes,
            &command_id,
            now,
            &mut |_: Point| false,
        )
        .map_err(|refusal| file_refused(refusal, Some("/params/expected_revision")))?;
        let column = |value: u64| i64::try_from(value).ok();
        row.file_device = column(placed.device);
        row.file_inode = column(placed.inode);
        row.file_size = column(placed.size);
        owner
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .record_decision_write(&new_revision, &row)
            .map_err(store_error)
    })
    .await
    .map_err(|e| internal(format!("timing write task: {e}")))?
}
