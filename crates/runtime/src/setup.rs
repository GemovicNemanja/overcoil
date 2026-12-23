//! First-run setup's one decision on the approval endpoint (`spec/policy/decisions.md`,
//! `decision.setup`; decision 0049): the first folder's registration and the connections the
//! person chose, appended as one record each in one transaction under one presence assertion.
//! When the person turned off running low-risk commands without asking, a `setting_change` that
//! says so goes ahead of the folder, so nothing in it is ever evaluated under the looser value
//! (`spec/policy/eligibility.md`, the setting and setup).
//!
//! It is served only while no folder is registered, and it registers one, so the transaction
//! that commits it ends the state it is served in: every later `decision.setup` is
//! `setup_done`. Each record is the one its own decision would append, checked as that decision
//! checks it, and the assertion's fingerprint binds the array of them in the order they are
//! appended, as every decision that appends several records binds them
//! (`spec/policy/presence.md`).

use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_protocol::decisions::{
    DecisionChallengeResult, DecisionSetupParams, DecisionSetupResult, SettingScope, SetupDecision,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{Capability, Principal};
use overcoil_protocol::presence::{
    PRESENCE_ASSERTION_VERSION, PresenceChallenge, PresenceDecision,
};
use overcoil_store::chain::{ChallengeRow, StoreError};
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    ClientEnrollment, Payload, PayloadKind, RootRegistration, SettingChange,
};

use overcoil_store::runs::PrincipalRow;

use crate::catalogue;
use crate::decisions::{checked_presence, internal, invalidate_after, store_error, to_map};
use crate::enrollment;
use crate::error;
use crate::ids;
use crate::ops::parse_params;
use crate::presence;
use crate::server::Shared;
use crate::settings_file::resolve::Context;
use crate::settings_file::safety;
use crate::unapproved::NEEDED_WHEN_ACCESS;

/// The most enrollments one setup decision holds: one for each tool setup connects.
const MOST_ENROLLMENTS: usize = 4;

/// What a setup decision appends, checked against the chain as it is now.
struct Planned {
    registration: RootRegistration,
    create: bool,
    enrollments: Vec<(ClientEnrollment, PrincipalRow, Vec<Capability>)>,
    /// Every record, in the order they are appended: the choice to ask when the person made it,
    /// the registration, then each enrollment followed by the capabilities it grants apart.
    payloads: Vec<Payload>,
    /// Whether the values in force ask presence of any record it appends.
    required: bool,
}

/// Refused once a folder is registered: setup is over.
fn setup_done() -> Box<ProtocolError> {
    error::simple(
        "setup_done",
        "A folder is registered, so setup is over: add folders and connect tools one at a time.",
    )
}

/// An enrollment's refusal pointed at its place in the setup decision rather than at the
/// `decision` member `decision.enroll_client` carries it in.
fn at_enrollment(mut refusal: Box<ProtocolError>, base: &str, index: usize) -> Box<ProtocolError> {
    if let Some(field) = refusal.field.take() {
        let inner = field.strip_prefix("/params/decision").unwrap_or(&field);
        refusal.field = Some(format!("{base}/enrollments/{index}{inner}"));
    }
    refusal
}

/// The record of the person's choice to be asked before low-risk work uses a saved secret, a
/// profile or a protected location, for everything: read 0, since no read of the settings file
/// found it.
fn ask_for_access(
    records: &[overcoil_store::chain::ChainRecord],
) -> Result<Payload, Box<ProtocolError>> {
    let previous = safety::in_force(records, NEEDED_WHEN_ACCESS, &Context::default())
        .ok_or_else(|| internal(format!("the catalogue has no key {NEEDED_WHEN_ACCESS}")))?;
    Ok(Payload::SettingChange(SettingChange {
        generation: None,
        key: NEEDED_WHEN_ACCESS.to_owned(),
        page_id: None,
        previous: previous.to_json(),
        read: 0,
        scope: SettingScope::Global,
        value: json!(true),
    }))
}

/// The checks `decision.setup` runs before presence, at the challenge and again at the
/// decision, in this order: no folder is registered; the root ID is well formed and no
/// registration ever carried it; the root as `decision.register_root` checks it; and each
/// enrollment, named once, as `decision.enroll_client` checks it, its writable roots free to
/// name the root this decision registers.
fn plan(
    store: &mut Store,
    support: &Path,
    decision: &SetupDecision,
    base: &str,
    now: i64,
) -> Result<Planned, Box<ProtocolError>> {
    if !catalogue::registered_roots(store)
        .map_err(store_error)?
        .is_empty()
    {
        return Err(setup_done());
    }
    if decision.enrollments.len() > MOST_ENROLLMENTS {
        return Err(error::error(
            "invalid_params",
            "Setup connects at most one client of each tool it offers.",
            Some(&format!("{base}/enrollments")),
            json!({}),
        ));
    }
    let root_field = format!("{base}/root_id");
    if !ids::is_id(&decision.root_id, "root_") {
        return Err(error::error(
            "invalid_params",
            "The root ID is the one a register_root challenge drew.",
            Some(&root_field),
            json!({}),
        ));
    }
    let records = store.records().map_err(store_error)?;
    let used = records.iter().any(|record| {
        matches!(&record.payload, Payload::RootRegistration(root)
            if root.root_id == decision.root_id)
    });
    if used {
        return Err(error::error(
            "invalid_params",
            "That root ID was registered before; a registration draws a new one.",
            Some(&root_field),
            json!({}),
        ));
    }
    let (registration, create) = crate::roots::build_registration(
        store,
        support,
        &decision.register_root,
        &format!("{base}/register_root"),
        &decision.root_id,
    )?;
    let mut required = presence::requires_presence(PayloadKind::RootRegistration, false)
        && crate::presence_settings::asked(store, PresenceDecision::AddFolder)?;
    let mut payloads = Vec::new();
    if decision.ask_for_access {
        payloads.push(ask_for_access(&records)?);
    }
    payloads.push(Payload::RootRegistration(registration.clone()));
    let mut enrollments = Vec::new();
    for (index, named) in decision.enrollments.iter().enumerate() {
        if decision.enrollments[..index]
            .iter()
            .any(|earlier| earlier.enrollment_id == named.enrollment_id)
        {
            return Err(error::error(
                "invalid_params",
                "An enrollment is named once.",
                Some(&format!("{base}/enrollments/{index}/enrollment_id")),
                json!({}),
            ));
        }
        let (enrollment, row) = enrollment::build_enrollment_beside(
            store,
            &records,
            named,
            Some(&decision.root_id),
            now,
        )
        .map_err(|refusal| at_enrollment(refusal, base, index))?;
        // Each enrollment keeps the presence its own decision takes.
        required = required
            || (presence::requires_presence(PayloadKind::ClientEnrollment, false)
                && crate::presence_settings::asked(store, PresenceDecision::ConnectClient)?);
        for capability in &named.grants {
            required = required || crate::presence_settings::grant_asked(store, *capability)?;
        }
        payloads.extend(enrollment::enrollment_payloads(&enrollment, &named.grants));
        enrollments.push((enrollment, row, named.grants.clone()));
    }
    Ok(Planned {
        registration,
        create,
        enrollments,
        payloads,
        required,
    })
}

/// `decision.challenge` for setup: every check `decision.setup` runs before presence, then a
/// challenge bound to the array of every record it would append now. The answer's payload is
/// the root registration.
pub(crate) async fn challenge(
    shared: &Arc<Shared>,
    decision: SetupDecision,
    value: String,
    now: i64,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let support = shared.paths.support.clone();
    shared
        .with_store(move |store| {
            let planned = plan(store, &support, &decision, "/params/setup", now)?;
            let fingerprint = presence::decisions_fingerprint(&planned.payloads);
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
            to_map(&DecisionChallengeResult {
                challenge: PresenceChallenge {
                    presence_assertion: PRESENCE_ASSERTION_VERSION,
                    challenge: value,
                    decision_fingerprint: fingerprint,
                    issued_at: to_time(now),
                    expires_at: to_time(expires_at),
                },
                payload: Some(to_map(&Payload::RootRegistration(planned.registration))?),
                readmissions: None,
                child_admissions: None,
                reacknowledgments: None,
                setting_changes: None,
            })
        })
        .await
        .map_err(internal)?
}

/// `decision.setup`: the folder created when asked and absent, then every record appended in one
/// transaction with the assertion checked and its challenge consumed, each enrollment's request
/// settled `approved` in it; then the example and the settings file written when asked, as
/// `decision.register_root` writes them, and the roots and catalogue served again.
pub async fn decide(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionSetupParams = parse_params(params)?;
    let (example, settings_file) = (params.example, params.settings_file);
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let support = shared.paths.support.clone();
    let (records, fingerprint, planned) = shared
        .with_store(move |store| {
            let planned = plan(store, &support, &params.decision, "/params/decision", now)?;
            let fingerprint = presence::decisions_fingerprint(&planned.payloads);
            let challenge = checked_presence(
                &owner,
                store,
                planned.required,
                params.presence.as_ref(),
                &fingerprint,
                now,
            )?;
            // The folder is made before the append, as `decision.register_root` makes it.
            if planned.create {
                std::fs::create_dir(&planned.registration.path).map_err(|error| {
                    error::error(
                        "invalid_params",
                        format!("The folder could not be created: {error}"),
                        Some("/params/decision/register_root/path"),
                        json!({"reason": "folder_missing"}),
                    )
                })?;
            }
            let records = store
                .append_decision(planned.payloads.clone(), &[], challenge.as_deref(), now)
                .map_err(|error| match error {
                    StoreError::EnrollmentNotPending { .. } => error::simple(
                        "enrollment_expired",
                        "A client\u{2019}s enrollment expired before the person decided.",
                    ),
                    other => store_error(other),
                })?;
            // A root registration changes what a pending confirmation's basis names.
            invalidate_after(&owner, store, now);
            Ok::<_, Box<ProtocolError>>((records, fingerprint, planned))
        })
        .await
        .map_err(internal)??;
    shared.enrollments.notify_waiters();
    let (example, settings_file) = crate::roots::after_registration(
        shared,
        Path::new(&planned.registration.path),
        example,
        settings_file,
    )
    .await;
    let registered = records
        .iter()
        .find(|record| matches!(record.payload, Payload::RootRegistration(_)))
        .ok_or_else(|| internal("the append wrote no registration".to_owned()))?;
    let root = crate::roots::listed_entry(
        shared,
        &planned.registration.root_id,
        &registered.recorded_at,
    );
    let principals: Vec<Principal> = planned
        .enrollments
        .iter()
        .map(|(enrollment, row, grants)| {
            let mut principal = enrollment::enrolled_principal(enrollment, row);
            for capability in grants {
                if !principal.capabilities.contains(capability) {
                    principal.capabilities.push(*capability);
                }
            }
            principal
        })
        .collect();
    to_map(&DecisionSetupResult {
        seq: registered.seq,
        recorded_at: registered.recorded_at.clone(),
        root,
        created: planned.create,
        example,
        settings_file,
        principals,
        decision_fingerprint: fingerprint,
    })
}
