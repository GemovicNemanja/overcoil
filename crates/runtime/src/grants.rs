//! Capabilities granted apart from enrollment (`spec/policy/decisions.md`, capabilities granted
//! apart; `spec/protocol/principals.md`). `spec/protocol/capabilities.json`'s
//! `granted_by_decision` names each one, the client kinds that may hold it and what the
//! principal's enrollment must hold first; no enrollment grants it.
//!
//! The person grants one to an enrolled principal on the approval endpoint with
//! `decision.grant_capability`, which always needs presence and appends a `capability_grant`, and
//! withdraws it with `decision.withdraw_capability`, a `revocation` of that record, which doesn't.
//! A principal's capabilities are its enrollment's set and every grant in force, read from the
//! chain for every request its sessions send, so a grant or a withdrawal applies to the next
//! request in sessions already open. A withdrawal also ends every `run.watch` that reads its run
//! only through the grant, with `access_lost`, and so does a lockdown, in which no grant verifies
//! and after which none is carried (`Shared::observe_integrity`).

use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_protocol::capabilities::{self, GrantedApart};
use overcoil_protocol::decisions::{
    CapabilityDecision, DecisionGrantCapabilityParams, DecisionGrantCapabilityResult,
    DecisionWithdrawCapabilityParams, DecisionWithdrawCapabilityResult,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{Capability, EnrollmentProgress, Principal};
use overcoil_store::chain::ChainRecord;
use overcoil_store::enrollments::EnrollmentRow;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    CapabilityGrant, Payload, PayloadKind, Revocation, RevocationSubject,
};

use crate::chain::ChainView;
use crate::decisions::{checked_presence, internal, invalid, store_error, to_map};
use crate::enrollment;
use crate::error;
use crate::ops::{Caller, parse_params};
use crate::presence;
use crate::server::Shared;
use crate::session::APP_PRINCIPAL_ID;

/// Which of the two decisions is being checked, which decides the members its refusals point at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Grant,
    Withdraw,
}

impl Decision {
    const fn capability_field(self) -> &'static str {
        match self {
            Self::Grant => "/params/decision/capability",
            Self::Withdraw => "/params/capability",
        }
    }

    const fn principal_field(self) -> &'static str {
        match self {
            Self::Grant => "/params/decision/principal_id",
            Self::Withdraw => "/params/principal_id",
        }
    }
}

/// Runs a grant's or a withdrawal's checks, in the order `spec/policy/decisions.md` gives, against
/// the current chain's records and the request that made the principal, and answers the payload
/// the decision appends. `request` is the principal's enrollment request, none for a principal
/// no client asked to become.
pub fn check(
    decision: Decision,
    records: &[ChainRecord],
    request: Option<&EnrollmentRow>,
    principal_id: &str,
    capability: Capability,
) -> Result<Payload, Box<ProtocolError>> {
    let entry = granted_apart(capability)?.ok_or_else(|| {
        invalid(
            decision.capability_field(),
            "Only a capability no enrollment grants is granted or withdrawn on its own.",
        )
    })?;
    if principal_id == APP_PRINCIPAL_ID {
        return Err(invalid(
            decision.principal_field(),
            "The app holds every capability already.",
        ));
    }
    let chain = ChainView::new(records);
    if chain.principal_revoked(principal_id) {
        return Err(error::simple(
            "client_revoked",
            "The person already revoked this client.",
        ));
    }
    let Some(enrollment) = chain.enrollment(principal_id) else {
        return Err(match request {
            Some(request) if request.state == EnrollmentProgress::AwaitingPerson => {
                enrollment::not_enrolled_yet(Some(request))
            }
            _ => error::error(
                "not_found",
                "No enrolled client has that ID.",
                None,
                json!({"resource": "client"}),
            ),
        });
    };
    let enrollment = enrollment.payload;
    if !entry.kinds.contains(&enrollment.client_kind) {
        return Err(invalid(
            decision.principal_field(),
            "No client of this kind can hold the capability.",
        ));
    }
    let in_force = chain.grant_in_force(principal_id, capability).is_some();
    match decision {
        Decision::Grant => {
            if !entry
                .requires
                .iter()
                .all(|required| enrollment.capabilities.contains(required))
            {
                return Err(invalid(
                    decision.principal_field(),
                    "The client\u{2019}s enrollment doesn\u{2019}t hold what the capability requires.",
                ));
            }
            if in_force {
                return Err(error::error(
                    "already_exists",
                    "The client holds the capability already.",
                    None,
                    json!({"revision": null}),
                ));
            }
            Ok(Payload::CapabilityGrant(CapabilityGrant {
                capability,
                principal_id: principal_id.to_owned(),
            }))
        }
        Decision::Withdraw => {
            if !in_force {
                return Err(error::error(
                    "not_found",
                    "The client holds no grant of the capability.",
                    None,
                    json!({"resource": "capability_grant"}),
                ));
            }
            Ok(Payload::Revocation(Revocation {
                capability: Some(capability),
                command_id: None,
                generation: None,
                output_folder_id: None,
                principal_id: Some(principal_id.to_owned()),
                root_id: None,
                running_flows: None,
                schedule_id: None,
                subject: RevocationSubject::CapabilityGrant,
            }))
        }
    }
}

fn granted_apart(capability: Capability) -> Result<Option<GrantedApart>, Box<ProtocolError>> {
    capabilities::granted_apart(capability).map_err(|e| internal(e.to_string()))
}

/// The payload `decision.challenge` fingerprints for a grant: the one `decision.grant_capability`
/// appends when nothing changes in between.
pub(crate) fn challenge_payload(
    store: &mut Store,
    records: &[ChainRecord],
    decision: &CapabilityDecision,
) -> Result<Payload, Box<ProtocolError>> {
    let request = store
        .enrollment_of(&decision.principal_id)
        .map_err(store_error)?;
    check(
        Decision::Grant,
        records,
        request.as_ref(),
        &decision.principal_id,
        decision.capability,
    )
}

/// The principal with its capabilities in force, as the chain holds them now.
fn principal_now(store: &Store, principal_id: &str) -> Result<Principal, Box<ProtocolError>> {
    let records = store.records().map_err(store_error)?;
    let chain = ChainView::new(&records);
    let enrollment = chain
        .enrollment(principal_id)
        .ok_or_else(|| internal("a principal decided on has no enrollment".to_owned()))?;
    let row = store
        .principal(principal_id)
        .map_err(store_error)?
        .ok_or_else(|| internal("an enrolled principal has no row".to_owned()))?;
    let mut principal = enrollment::enrolled_principal(&enrollment.payload, &row);
    principal.capabilities = chain
        .capabilities_in_force(principal_id)
        .unwrap_or(principal.capabilities);
    Ok(principal)
}

/// `decision.grant_capability`: the `capability_grant` appended with its presence assertion,
/// which consumes its challenge in the same transaction.
pub(crate) async fn grant(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionGrantCapabilityParams = parse_params(params)?;
    let answering = crate::requests::Answering::named(
        params.request_id.clone(),
        overcoil_protocol::ops::ClientRequestKind::GrantCapability,
        &params.decision,
    )?;
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let result = shared
        .with_store(move |store| {
            if let Some(answering) = &answering {
                answering.check(store, now)?;
            }
            store.settle_expired_enrollments(now).map_err(store_error)?;
            let records = store.records().map_err(store_error)?;
            let payload = challenge_payload(store, &records, &params.decision)?;
            let fingerprint = presence::decision_fingerprint(&payload);
            let required = presence::requires_presence(PayloadKind::CapabilityGrant, false)
                && crate::presence_settings::grant_asked(store, params.decision.capability)?;
            let challenge = checked_presence(
                &owner,
                store,
                required,
                params.presence.as_ref(),
                &fingerprint,
                now,
            )?;
            let request_id = answering
                .as_ref()
                .map(|answering| answering.request_id.as_str());
            let record = store
                .append_answering(vec![payload], &[], request_id, challenge.as_deref(), now)
                .map_err(store_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            Ok::<_, Box<ProtocolError>>(DecisionGrantCapabilityResult {
                seq: record.seq,
                recorded_at: record.recorded_at,
                principal: principal_now(store, &params.decision.principal_id)?,
                decision_fingerprint: fingerprint,
            })
        })
        .await
        .map_err(internal)??;
    to_map(&result)
}

/// `decision.withdraw_capability`: a `revocation` of the grant, with no presence; once it has
/// committed, every `run.watch` that read its run only through the grant ends with
/// `access_lost`.
pub(crate) async fn withdraw(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionWithdrawCapabilityParams = parse_params(params)?;
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let result = shared
        .with_store(move |store| {
            store.settle_expired_enrollments(now).map_err(store_error)?;
            let records = store.records().map_err(store_error)?;
            let request = store
                .enrollment_of(&params.principal_id)
                .map_err(store_error)?;
            let payload = check(
                Decision::Withdraw,
                &records,
                request.as_ref(),
                &params.principal_id,
                params.capability,
            )?;
            let fingerprint = presence::asked_fingerprint(
                "withdraw_capability",
                &overcoil_protocol::decisions::CapabilityDecision {
                    principal_id: params.principal_id.clone(),
                    capability: params.capability,
                },
            );
            let challenge = crate::presence_settings::checked_when_asked(
                &owner,
                store,
                overcoil_protocol::presence::PresenceDecision::WithdrawCapability,
                params.presence.as_ref(),
                &fingerprint,
                now,
            )?;
            let record = store
                .append_decision(vec![payload], &[], challenge.as_deref(), now)
                .map_err(store_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            Ok::<_, Box<ProtocolError>>(DecisionWithdrawCapabilityResult {
                seq: record.seq,
                recorded_at: record.recorded_at,
                principal: principal_now(store, &params.principal_id)?,
            })
        })
        .await
        .map_err(internal)??;
    shared
        .grant_withdrawals
        .send_modify(|version| *version = version.wrapping_add(1));
    to_map(&result)
}

/// The caller with the capabilities in force for its principal now: its enrollment's set and
/// every grant in force. A principal of a kind no capability is granted apart to, and the app,
/// keep what their session holds. A principal no longer enrolled keeps its session's set without
/// any capability granted apart, until the revocation closes the session; a capability the
/// registry can't place is dropped too. A principal that writes proposals also has its writable
/// roots read again ([`writable_roots`]).
pub(crate) async fn in_force(
    shared: &Arc<Shared>,
    caller: &Caller,
) -> Result<Caller, Box<ProtocolError>> {
    let grantable =
        capabilities::grantable_to(caller.principal.kind).map_err(|e| internal(e.to_string()))?;
    let writes = caller
        .principal
        .capabilities
        .contains(&Capability::ProposalsWrite);
    if caller.is_app() || !(grantable || writes) {
        return Ok(caller.clone());
    }
    let principal_id = caller.principal.principal_id.clone();
    let (in_force, writable) = shared
        .with_store(move |store| {
            let records = store.records()?;
            let in_force = ChainView::new(&records).capabilities_in_force(&principal_id);
            let writable = if writes {
                writable_roots(&records, &principal_id)
            } else {
                None
            };
            Ok::<_, overcoil_store::chain::StoreError>((in_force, writable))
        })
        .await
        .map_err(internal)?
        .map_err(store_error)?;
    let mut caller = caller.clone();
    if grantable {
        caller.principal.capabilities = standing(in_force, caller.principal.capabilities);
    }
    if let Some(writable) = writable {
        caller.principal.writable_roots = writable;
    }
    Ok(caller)
}

/// The safety key that opens a folder added after a client connected to it
/// (`spec/storage/settings.json`).
pub const AGENTS_WRITE_NEW_FOLDERS: &str = "connections.agents_write_new_folders";

/// The roots a principal may write into now: those its enrollment names, and, while
/// `connections.agents_write_new_folders` is true in force for it on the chain, every root
/// registered after its enrollment was recorded (`spec/protocol/principals.md`, writable
/// roots). None for a principal no longer enrolled, which keeps its session's roots until the
/// revocation closes the session. The caller reads `records` from the store, so a chain it
/// can't read fails the request closed.
pub(crate) fn writable_roots(records: &[ChainRecord], principal_id: &str) -> Option<Vec<String>> {
    let chain = ChainView::new(records);
    let enrollment = chain.enrollment(principal_id)?;
    let mut roots = enrollment.payload.writable_roots.clone();
    let context = crate::settings_file::resolve::Context {
        client: Some(&enrollment.payload.name),
        ..Default::default()
    };
    let opened =
        crate::settings_file::safety::in_force_bool(records, AGENTS_WRITE_NEW_FOLDERS, &context)
            == Some(true);
    if opened {
        for root in chain.roots() {
            if root.seq > enrollment.seq && !roots.contains(&root.payload.root_id) {
                roots.push(root.payload.root_id);
            }
        }
    }
    Some(roots)
}

/// The capabilities a request is answered under, from the chain's capabilities in force for
/// the principal and the set its session holds: the chain's while the principal is enrolled,
/// and otherwise the session's set without any capability granted apart, or any the registry
/// can't place.
pub fn standing(in_force: Option<Vec<Capability>>, session: Vec<Capability>) -> Vec<Capability> {
    match in_force {
        Some(capabilities) => capabilities,
        None => session
            .into_iter()
            .filter(|capability| matches!(granted_apart(*capability), Ok(None)))
            .collect(),
    }
}
