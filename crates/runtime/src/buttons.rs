//! `decision.set_buttons` (`spec/policy/decisions.md`, `decision.set_buttons`; decision 0027):
//! the Commands window's switches rewrite a command file's `buttons` on the person's decision.
//!
//! The write changes no other member. Turning a button on, when the command's approval in force
//! covers its current file, carries a presence assertion and appends an admission of the written
//! file: the approval in force repeated at the next generation with the written full-file
//! revision and its buttons, re-acknowledging the flows the decision names as `decision.admit`
//! does. Every other change carries no presence and appends nothing: turning a button on that no
//! approval covers leaves a file that needs its one tap, and turning one off keeps the approval.

use std::sync::{Arc, PoisonError};

use serde_json::{Map, Value, json};

use overcoil_catalogue::{Catalogue, Composition, Entry, scan};
use overcoil_format::{Button, Document, parse_document, remove_member, set_member, v2};
use overcoil_protocol::decisions::{
    DecisionChallengeResult, DecisionSetButtonsParams, DecisionSetButtonsResult, Readmission,
    SetButtonsDecision,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::CatalogueState;
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceChallenge};
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::chain::{ChainRecord, ChallengeRow, StoreError};
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;
use overcoil_store::policy::{Admission, Payload};
use overcoil_store::profiles::ProfileRow;

use crate::catalogue::row_from_entry;
use crate::chain::ChainView;
use crate::composite::carry::Appended;
use crate::composite::decide::{self, Deciding, Group};
use crate::decisions::{
    ExamplesSeen, checked_presence, internal, invalid, invalidate_after, store_error, to_map,
};
use crate::error;
use crate::lifecycle::{file_refused, present_entry};
use crate::ops::parse_params;
use crate::presence;
use crate::server::Shared;
use crate::session::APP_PRINCIPAL_ID;
use crate::writes::{self, Expect, Point, Target};

/// What a switch does to the command's file now: the file it reads, the buttons it should list,
/// the bytes the write leaves, and whether it turns a button on.
struct Switch {
    entry: Entry,
    target: Target,
    /// The file's full-file revision, the one the window showed.
    current: String,
    /// The buttons the file should list, in [`Button::ALL`]'s order.
    wanted: Vec<Button>,
    /// The written bytes and their full-file revision, or none when the file already lists
    /// exactly `wanted`.
    written: Option<(Vec<u8>, String)>,
    /// Whether `wanted` holds a button the file doesn't list.
    turns_on: bool,
}

impl Switch {
    /// The full-file revision the file has once the switch is made.
    fn revision(&self) -> &str {
        self.written
            .as_ref()
            .map_or(self.current.as_str(), |(_, revision)| revision.as_str())
    }
}

/// The admission a switch appends, with the flows it re-acknowledges.
struct Approval {
    admission: Admission,
    reacknowledged: Vec<Group>,
}

impl Approval {
    /// Every record appended, in order: the admission, then each flow's admission and its
    /// enablements, which one assertion covers.
    fn payloads(&self) -> Vec<Payload> {
        let mut payloads = vec![Payload::Admission(self.admission.clone())];
        payloads.extend(self.reacknowledged.iter().map(Group::payload));
        payloads
    }
}

/// Every check of `decision.set_buttons` before the approval question, in the order of
/// `spec/policy/decisions.md`: the parameters, then the file, reached as an archive reaches it,
/// then the write. `at` is the decision's pointer.
fn switch(
    shared: &Shared,
    catalogue: &Catalogue,
    decision: &SetButtonsDecision,
    at: &str,
) -> Result<Switch, Box<ProtocolError>> {
    let buttons_field = format!("{at}/buttons");
    if decision
        .buttons
        .iter()
        .enumerate()
        .any(|(index, button)| decision.buttons[..index].contains(button))
    {
        return Err(invalid(
            &buttons_field,
            "Each button is named at most once.",
        ));
    }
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
    .ok_or_else(|| internal("a switch that read no file".to_owned()))?;
    let document = parse_document(&bytes).document.ok_or_else(|| {
        error::error(
            "command_invalid",
            "The command\u{2019}s current source fails validation.",
            Some(&format!("{at}/command_id")),
            json!({}),
        )
    })?;
    let wanted = Button::listed(Some(&decision.buttons));
    if let Document::V2(command) = &document
        && command.kind == v2::Kind::Service
        && !wanted.is_empty()
    {
        return Err(invalid(
            &buttons_field,
            "A service runs only within a flow\u{2019}s scope, so no button can run it.",
        ));
    }
    let listed = document.buttons();
    let turns_on = wanted.iter().any(|button| !listed.contains(button));
    let written = if wanted == listed {
        None
    } else {
        let edited = if wanted.is_empty() {
            remove_member(&bytes, "buttons")
        } else {
            let values: Vec<Value> = wanted.iter().map(|b| Value::from(b.as_str())).collect();
            set_member(&bytes, "buttons", &Value::Array(values))
        }
        .map_err(|e| internal(format!("rewriting the buttons failed: {e}")))?;
        // The write changes `buttons` alone, which is outside the executable digest.
        let changed = parse_document(&edited)
            .document
            .ok_or_else(|| internal("the rewritten buttons left the file invalid".to_owned()))?;
        if changed.executable_digest() != document.executable_digest()
            || changed.buttons() != wanted
        {
            return Err(internal(
                "the rewritten buttons changed more than the buttons".to_owned(),
            ));
        }
        let revision = overcoil_format::full_file_revision(&edited);
        Some((edited, revision))
    };
    Ok(Switch {
        entry,
        target,
        current: decision.expected_revision.clone(),
        wanted,
        written,
        turns_on,
    })
}

/// Whether the command's approval in force covers its current file: the admission gate holds
/// for it as for any run of it now, a flow's every pin included.
pub(crate) fn covered(
    shared: &Shared,
    store: &Store,
    catalogue: &Catalogue,
    records: &[ChainRecord],
    rows: &[ProfileRow],
    entry: &Entry,
) -> bool {
    let Some(command_id) = entry.id.as_deref() else {
        return false;
    };
    let key = shared.commitment_key();
    if entry.flow().is_some() {
        let composition = Composition::from_catalogue(catalogue);
        // What can't be read lets no changed child run without approval.
        let read = crate::unapproved::Read::of(shared, store, records)
            .ok()
            .flatten();
        let world = crate::composite::facts::World {
            catalogue,
            composition: &composition,
            records,
            profiles: rows,
            key: &key,
            without_approval: read.as_ref().map(crate::unapproved::Read::view),
        };
        let Some(flow) = world
            .member(command_id)
            .and_then(overcoil_catalogue::Member::flow)
        else {
            return false;
        };
        let facts = world.flow_facts(flow);
        let children = world.children_facts(&facts, 1);
        return world.flow_admits(flow, entry, &children, &[]).is_ok();
    }
    let entries = catalogue.by_id(command_id);
    let nothing_bound = overcoil_engine::bind::Bound::new();
    crate::gates::admits(&crate::gates::Facts {
        entry,
        conflict: &entries,
        records,
        integrity: store.integrity(),
        principal_id: APP_PRINCIPAL_ID,
        schedule_id: None,
        bound: &nothing_bound,
        active_runs: &[],
        queued: 0,
        commitment_key: &key,
        user: &shared.user,
        bash_dir: shared.bash_dir.as_deref(),
        profiles: rows,
        session: &shared.session,
        captured_digest: None,
        full_disk_access: shared.access.check(),
        queue_limit: shared.limits.queued(),
        basis: None,
        proposal: false,
        step: None,
        run_dir: None,
        // An approval in force covers the file, never a run without one.
        unapproved: None,
    })
    .is_ok()
}

/// The admission a switch appends, or none: only a switch that turns a button on, for a command
/// whose approval in force covers its current file, appends one. It repeats that approval at the
/// next generation with the written full-file revision and buttons, every other member as it
/// was, and re-acknowledges the flows the decision names.
#[expect(
    clippy::too_many_arguments,
    reason = "the facts one hold on the store reads"
)]
fn approval(
    shared: &Shared,
    store: &Store,
    records: &[ChainRecord],
    rows: &[ProfileRow],
    examples: &std::collections::BTreeMap<String, Option<String>>,
    switch: &Switch,
    decision: &SetButtonsDecision,
    at: &str,
    now: i64,
) -> Result<Option<Approval>, Box<ProtocolError>> {
    let catalogue = shared.catalogue();
    if !switch.turns_on || !covered(shared, store, &catalogue, records, rows, &switch.entry) {
        return Ok(None);
    }
    let in_force = ChainView::new(records)
        .admission(&decision.command_id)
        .ok_or_else(|| internal("a covered file with no admission".to_owned()))?
        .payload;
    let admission = Admission {
        generation: in_force.generation + 1,
        full_file_revision: switch.revision().to_owned(),
        buttons: Admission::buttons_of(switch.wanted.clone()),
        ..in_force
    };
    let composition = Composition::from_catalogue(&catalogue);
    let ctx = Deciding {
        shared,
        store,
        catalogue: &catalogue,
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
    Ok(Some(Approval {
        admission,
        reacknowledged,
    }))
}

/// The examples revision of each flow the decision re-acknowledges, read before the writer is
/// held, as `decision.admit` reads them.
async fn examples_revisions(
    shared: &Shared,
    decision: &SetButtonsDecision,
) -> std::collections::BTreeMap<String, Option<String>> {
    ExamplesSeen::revisions(
        shared,
        decision
            .reacknowledge
            .iter()
            .map(|flow| flow.command_id.as_str()),
    )
    .await
}

/// `decision.challenge` with `set_buttons`: every check of the decision but presence, then a
/// challenge bound to the admission it would append now and the flows it re-acknowledges. A
/// switch that appends nothing takes no presence, so it has nothing to bind.
pub(crate) async fn challenge(
    shared: &Arc<Shared>,
    decision: SetButtonsDecision,
    value: String,
    now: i64,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let at = "/params/set_buttons";
    let examples = examples_revisions(shared, &decision).await;
    let switch = switch(shared, &shared.catalogue(), &decision, at)?;
    let owner = Arc::clone(shared);
    shared
        .with_store(move |store| {
            let records = store.records().map_err(store_error)?;
            let rows = store.profiles().map_err(store_error)?;
            let Some(approval) = approval(
                &owner, store, &records, &rows, &examples, &switch, &decision, at, now,
            )?
            else {
                return Err(invalid(
                    &format!("{at}/buttons"),
                    "This change appends no approval, so it takes no Touch ID.",
                ));
            };
            let fingerprint = presence::decisions_fingerprint(&approval.payloads());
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
            let reacknowledgments = approval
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
                payload: Some(to_map(&Payload::Admission(approval.admission))?),
                readmissions: None,
                child_admissions: None,
                reacknowledgments: (!reacknowledgments.is_empty()).then_some(reacknowledgments),
                setting_changes: None,
            })
        })
        .await
        .map_err(internal)?
}

/// `decision.set_buttons`: the file's `buttons` rewritten, and the admission of the written file
/// appended when the switch turns a button on over an approval that covers the file.
pub(crate) async fn set_buttons(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionSetButtonsParams = parse_params(params)?;
    let decision = params.decision();
    let at = "/params";
    let examples = examples_revisions(shared, &decision).await;
    let _writer = shared.writer.lock().await;
    let switch = switch(shared, &shared.catalogue(), &decision, at)?;
    let now = shared.now_ms();
    // The approval question and the presence check come before anything is written, so a
    // refused assertion leaves the file as it was.
    let owner = Arc::clone(shared);
    let (switch, approval, challenge) = shared
        .with_store(move |store| {
            let records = store.records().map_err(store_error)?;
            let rows = store.profiles().map_err(store_error)?;
            let approval = approval(
                &owner, store, &records, &rows, &examples, &switch, &decision, at, now,
            )?;
            let fingerprint = approval
                .as_ref()
                .map(|approval| presence::decisions_fingerprint(&approval.payloads()))
                .unwrap_or_default();
            let required = approval.is_some()
                && crate::presence_settings::asked(
                    store,
                    overcoil_protocol::presence::PresenceDecision::ButtonOn,
                )?;
            let challenge = checked_presence(
                &owner,
                store,
                required,
                params.presence.as_ref(),
                &fingerprint,
                now,
            )?;
            Ok::<_, Box<ProtocolError>>((switch, approval, challenge))
        })
        .await
        .map_err(internal)??;
    // The file is written first, then the admission committed naming the written revision; a
    // commit that fails leaves a file that needs approval, which only narrows.
    if let Some((bytes, revision)) = &switch.written {
        write(shared, &switch, bytes, revision, now).await?;
    }
    let seq = match approval {
        Some(approval) => {
            let owner = Arc::clone(shared);
            let seq = shared
                .with_store(move |store| {
                    let records = store
                        .append_admission_decision(
                            approval.payloads(),
                            &[],
                            &[],
                            challenge.as_deref(),
                            now,
                        )
                        .map_err(|error| match error {
                            StoreError::ScheduleChanged { .. } => {
                                crate::schedules::Refusal::Schedule("state_mismatch").error()
                            }
                            other => store_error(other),
                        })?;
                    invalidate_after(&owner, store, now);
                    records
                        .first()
                        .map(|record| record.seq)
                        .ok_or_else(|| internal("the append wrote no admission".to_owned()))
                })
                .await
                .map_err(internal)??;
            Some(seq)
        }
        None => None,
    };
    if switch.written.is_some() {
        // The writer is held, as a refresh needs.
        crate::catalogue::refresh(shared, now).await;
    }
    to_map(&DecisionSetButtonsResult {
        command_id: params.command_id,
        full_file_revision: switch.revision().to_owned(),
        buttons: switch.wanted,
        seq,
    })
}

/// The `write` transaction for the switch's bytes: containment and the revision the window
/// showed, the bytes put in place, then the written revision with the app principal as its
/// writer and the path's catalogue row (`spec/storage/transactions.md`, buttons).
async fn write(
    shared: &Arc<Shared>,
    switch: &Switch,
    bytes: &[u8],
    revision: &str,
    now: i64,
) -> Result<(), Box<ProtocolError>> {
    let command_id = switch
        .entry
        .id
        .clone()
        .ok_or_else(|| internal("a switch for a file without an ID".to_owned()))?;
    let written_entry = scan::classify(
        switch.target.root.clone(),
        switch.target.path.clone(),
        switch.target.root.path.join(&switch.target.path),
        bytes.to_vec(),
        None,
    );
    if written_entry.state != CatalogueState::Valid {
        return Err(internal(
            "the switch's bytes don't classify valid".to_owned(),
        ));
    }
    let mut row = row_from_entry(&written_entry, now);
    let new_revision = NewRevision {
        command_id: command_id.clone(),
        full_file_revision: revision.to_owned(),
        origin: RevisionOrigin::Managed,
        written_by: Some(APP_PRINCIPAL_ID.to_owned()),
        first_observed_at: now,
        source: bytes.to_vec(),
    };
    let target = switch.target.clone();
    let expect = Expect::Revision(switch.current.clone());
    let bytes = bytes.to_vec();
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
    .map_err(|e| internal(format!("buttons write task: {e}")))?
}
