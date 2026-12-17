//! Clients' requests for a decision only the person makes (`spec/protocol/operations.md`,
//! `request.create` and `request.status`; `spec/policy/decisions.md`, requests).
//!
//! A client asks on the protocol endpoint with `request.create`: the runtime checks the decision
//! it holds as the operation that answers its kind checks its parameters and references, without
//! presence and without deciding anything, and records it pending. The person reads the pending
//! requests on the approval endpoint with `request.pending`, and answers one with its decision's
//! own operation naming it in `request_id`, or declines it with `decision.decline_request`.
//!
//! A request decides nothing: it appends no policy record, and nothing any principal may do reads
//! the `client_requests` table. Its `request_id` is the request's own ID; the envelope's
//! `request_id`, which deduplicates a `request.create`, is another value.

use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use overcoil_protocol::capabilities;
use overcoil_protocol::decisions::{
    ArtifactDecision, CapabilityDecision, DecisionDeclineRequestParams,
    DecisionDeclineRequestResult, DeclinedState, MAX_NOTE_BYTES, PendingRequest,
    ProfileDeleteDecision, ProfileSaveDecision, RequestPendingParams, RequestPendingResult,
    Requester, RetentionChoice, RootDecision, SecretImportDecision, SecretImportFailure,
    StateResetDecision,
};
use overcoil_protocol::envelope::{ProtocolError, Request};
use overcoil_protocol::ops::{
    Capability, ClientRequest, ClientRequestKind, ClientRequestState, OperationName,
    RequestCreateParams, RequestCreateResult, RequestStatusParams,
};
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;
use overcoil_store::requests::{CreateOutcome, REQUEST_LIFETIME_MS, RequestRow};

use crate::chain::ChainView;
use crate::decisions::{
    build_profile_delete, build_profile_save, internal, invalid, store_error, to_map,
};
use crate::enrollment;
use crate::error;
use crate::grants;
use crate::ops::{Answer, Caller, answer, parse_params, reached_run, served};
use crate::server::Shared;

/// The field a request's ID is refused at, in a decision and in `decision.decline_request`.
const REQUEST_FIELD: &str = "/params/request_id";

/// A request that isn't pending, or that the principal can't see: `not_found` with resource
/// `request`.
pub(crate) fn not_pending() -> Box<ProtocolError> {
    error::error(
        "not_found",
        "No request waiting for the person has that ID.",
        Some(REQUEST_FIELD),
        json!({"resource": "request"}),
    )
}

/// The canonical text of a decision a request holds, which two requests of one principal, and a
/// request and the decision answering it, are compared by.
pub(crate) fn decision_text<T: Serialize>(decision: &T) -> Result<String, Box<ProtocolError>> {
    let value = serde_json::to_value(decision).map_err(|e| internal(e.to_string()))?;
    String::from_utf8(overcoil_format::canonical_json(&value)).map_err(|e| internal(e.to_string()))
}

/// The request a decision answers: its ID, the kind the decision is, and the decision's
/// canonical text.
pub(crate) struct Answering {
    pub request_id: String,
    pub kind: ClientRequestKind,
    pub decision_json: String,
}

impl Answering {
    /// The request a decision names, if it names one.
    pub(crate) fn named<T: Serialize>(
        request_id: Option<String>,
        kind: ClientRequestKind,
        decision: &T,
    ) -> Result<Option<Self>, Box<ProtocolError>> {
        request_id
            .map(|request_id| {
                Ok(Self {
                    request_id,
                    kind,
                    decision_json: decision_text(decision)?,
                })
            })
            .transpose()
    }

    /// Checked with the store held, before the decision's own checks: the request must be
    /// pending and not past its expiry, and hold exactly this decision. Expired requests are
    /// settled first, so an expired one is never answered late.
    pub(crate) fn check(&self, store: &mut Store, now: i64) -> Result<(), Box<ProtocolError>> {
        store.settle_expired_requests(now).map_err(store_error)?;
        let row = store
            .client_request(&self.request_id)
            .map_err(store_error)?
            .filter(|row| row.state == ClientRequestState::Pending)
            .ok_or_else(not_pending)?;
        if row.kind != self.kind || row.decision_json != self.decision_json {
            return Err(invalid(
                REQUEST_FIELD,
                "The request holds another decision; answer it with exactly the decision it holds.",
            ));
        }
        Ok(())
    }
}

/// The decision of a request, read strictly as the kind's own decision, its faults placed under
/// `/params/decision`.
fn read_decision<T: DeserializeOwned>(
    decision: &Map<String, Value>,
) -> Result<T, Box<ProtocolError>> {
    parse_params::<T>(decision).map_err(|mut refusal| {
        refusal.field = refusal
            .field
            .as_deref()
            .map(|field| field.replacen("/params", "/params/decision", 1));
        refusal
    })
}

/// The capabilities that let a principal ask for each kind; any one suffices, and none means
/// the kind's own checks decide (`spec/protocol/operations.md`, `request.create`).
fn needed(kind: ClientRequestKind) -> &'static [Capability] {
    match kind {
        ClientRequestKind::ProfileSave
        | ClientRequestKind::ProfileDelete
        | ClientRequestKind::StateReset
        | ClientRequestKind::RegisterRoot
        | ClientRequestKind::Retention
        | ClientRequestKind::SecretImport
        | ClientRequestKind::SecretAdd => &[Capability::ProposalsWrite],
        ClientRequestKind::Artifact => &[Capability::RunsObserveOwn, Capability::RunsObserveAll],
        ClientRequestKind::GrantCapability => &[],
    }
}

/// A profile request must name a profile some approval in force names; any other the principal
/// changes itself.
fn named_by_an_approval(store: &Store, name: &str) -> Result<(), Box<ProtocolError>> {
    let records = store.records().map_err(store_error)?;
    if ChainView::new(&records).admitted_users(name).is_empty() {
        return Err(invalid(
            "/params/decision/name",
            "No approved command uses this profile; change it with profile.save or profile.delete.",
        ));
    }
    Ok(())
}

/// Checks a request's decision as the kind's operation checks its parameters and references,
/// without presence and deciding nothing, and answers its canonical text.
async fn checked(
    shared: &Arc<Shared>,
    caller: &Caller,
    kind: ClientRequestKind,
    decision: &Map<String, Value>,
) -> Result<String, Box<ProtocolError>> {
    let needs = needed(kind);
    if !needs.is_empty() && !needs.iter().any(|capability| caller.has(*capability)) {
        return Err(error::error(
            "capability_denied",
            "This client lacks the capability the request\u{2019}s kind needs.",
            None,
            json!({"capability": needs[0].as_str()}),
        ));
    }
    match kind {
        ClientRequestKind::ProfileSave => {
            let decision: ProfileSaveDecision = read_decision(decision)?;
            let text = decision_text(&decision)?;
            shared
                .with_store(move |store| {
                    let records = store.records().map_err(store_error)?;
                    let rows = store.profiles().map_err(store_error)?;
                    build_profile_save(&decision, &records, &rows)?;
                    named_by_an_approval(store, &decision.name)
                })
                .await
                .map_err(internal)??;
            Ok(text)
        }
        ClientRequestKind::ProfileDelete => {
            let decision: ProfileDeleteDecision = read_decision(decision)?;
            let text = decision_text(&decision)?;
            shared
                .with_store(move |store| {
                    let rows = store.profiles().map_err(store_error)?;
                    build_profile_delete(&decision, &rows)?;
                    named_by_an_approval(store, &decision.name)
                })
                .await
                .map_err(internal)??;
            Ok(text)
        }
        ClientRequestKind::GrantCapability => {
            let decision: CapabilityDecision = read_decision(decision)?;
            let text = decision_text(&decision)?;
            let for_itself = decision.principal_id == caller.principal.principal_id;
            let of_its_kind = capabilities::granted_apart(decision.capability)
                .map_err(|e| internal(e.to_string()))?
                .is_some_and(|entry| {
                    entry.requestable && entry.kinds.contains(&caller.principal.kind)
                });
            if !for_itself || !of_its_kind {
                return Err(invalid(
                    "/params/decision",
                    "A client asks only for itself, for a capability granted apart to clients of its kind that a client may ask for.",
                ));
            }
            let now = shared.now_ms();
            shared
                .with_store(move |store| {
                    store.settle_expired_enrollments(now).map_err(store_error)?;
                    let records = store.records().map_err(store_error)?;
                    grants::challenge_payload(store, &records, &decision).map(|_| ())
                })
                .await
                .map_err(internal)??;
            Ok(text)
        }
        ClientRequestKind::Artifact => {
            let decision: ArtifactDecision = read_decision(decision)?;
            let text = decision_text(&decision)?;
            let row = reached_run(shared, caller, decision.run_id.clone())
                .await
                .and_then(|(row, reach)| served(OperationName::ArtifactList, reach).map(|()| row))
                .map_err(|mut refusal| {
                    if refusal.code == "run_not_found" {
                        refusal.field = Some("/params/decision/run_id".to_owned());
                    }
                    refusal
                })?;
            let name = decision.name.clone();
            let found = shared
                .with_store(move |store| store.artifact(&row.run_id, &name))
                .await
                .map_err(internal)?
                .map_err(store_error)?;
            if found.is_none() {
                return Err(error::error(
                    "not_found",
                    "The run admitted no artifact by that name.",
                    Some("/params/decision/name"),
                    json!({"resource": "artifact"}),
                ));
            }
            Ok(text)
        }
        ClientRequestKind::RegisterRoot => {
            let decision: RootDecision = read_decision(decision)?;
            let text = decision_text(&decision)?;
            let support = shared.paths.support.clone();
            shared
                .with_store(move |store| {
                    crate::roots::check_root(store, &support, &decision, "/params/decision")
                })
                .await
                .map_err(internal)??;
            Ok(text)
        }
        ClientRequestKind::Retention => {
            let decision: RetentionChoice = read_decision(decision)?;
            let text = decision_text(&decision)?;
            crate::keeping::checked(shared, "decision", &decision)?;
            Ok(text)
        }
        ClientRequestKind::SecretAdd => Err(crate::typed::not_by_request_create()),
        ClientRequestKind::SecretImport => {
            let decision: SecretImportDecision = read_decision(decision)?;
            crate::imports::check(&decision, "/params/decision")?;
            decision_text(&decision)
        }
        ClientRequestKind::StateReset => {
            let decision: StateResetDecision = read_decision(decision)?;
            let text = decision_text(&decision)?;
            let catalogue = shared.catalogue();
            let writable = catalogue.by_id(&decision.command_id).iter().any(|entry| {
                caller
                    .principal
                    .writable_roots
                    .contains(&entry.root.root_id)
            });
            if !writable {
                return Err(error::error(
                    "command_not_found",
                    format!(
                        "No command in a folder this client may write has the ID {}.",
                        decision.command_id
                    ),
                    Some("/params/decision/command_id"),
                    json!({"reference": decision.command_id}),
                ));
            }
            Ok(text)
        }
    }
}

/// `request.create`, deduplicated by the envelope's `request_id`.
pub async fn request_create(shared: &Arc<Shared>, caller: &Caller, request: &Request) -> Answer {
    crate::examples::deduplicated(shared, caller, request, || {
        create(shared, caller, &request.params)
    })
    .await
}

async fn create(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: RequestCreateParams = parse_params(params)?;
    let decision_json = checked(shared, caller, params.kind, &params.decision).await?;
    record(shared, caller, params.kind, decision_json).await
}

/// Records a checked request as pending, or answers with the same principal's pending request of
/// the same kind and decision, and answers its ID and state.
pub(crate) async fn record(
    shared: &Arc<Shared>,
    caller: &Caller,
    kind: ClientRequestKind,
    decision_json: String,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let now = shared.now_ms();
    let row = RequestRow {
        request_id: enrollment::random_id("req_", now)?,
        principal_id: caller.principal.principal_id.clone(),
        kind,
        decision_json,
        state: ClientRequestState::Pending,
        created_at: now,
        expires_at: now.saturating_add(REQUEST_LIFETIME_MS),
        ended_at: None,
        note: None,
        failures_json: None,
    };
    let outcome = shared
        .with_store(move |store| store.create_request(&row, now))
        .await
        .map_err(internal)?
        .map_err(store_error)?;
    let row = match outcome {
        CreateOutcome::Created(row) => {
            // A new page joins Needs you, which the helper says (`ARCHITECTURE.md` §9.5).
            shared.needs_you_changed();
            row
        }
        CreateOutcome::Existing(row) => row,
        CreateOutcome::TooMany => {
            return Err(error::simple(
                "too_many_requests",
                "This client has as many requests waiting for the person as it may.",
            ));
        }
    };
    to_map(&RequestCreateResult {
        request_id: row.request_id,
        state: row.state,
    })
}

fn decision_of(row: &RequestRow) -> Result<Map<String, Value>, Box<ProtocolError>> {
    match serde_json::from_str(&row.decision_json) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(internal(format!(
            "request {} holds no decision object",
            row.request_id
        ))),
    }
}

/// The entries a decided secret import kept no value for, when the request is one.
fn failures_of(row: &RequestRow) -> Result<Option<Vec<SecretImportFailure>>, Box<ProtocolError>> {
    row.failures_json
        .as_deref()
        .map(|text| serde_json::from_str(text).map_err(|e| internal(e.to_string())))
        .transpose()
}

/// `request.status`: one of the principal's own requests.
pub async fn request_status(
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
    let params: RequestStatusParams = parse_params(params)?;
    let now = shared.now_ms();
    let row = shared
        .with_store(move |store| {
            store.settle_expired_requests(now)?;
            store.client_request(&params.request_id)
        })
        .await
        .map_err(internal)?
        .map_err(store_error)?
        .filter(|row| row.principal_id == caller.principal.principal_id)
        .ok_or_else(|| {
            error::error(
                "not_found",
                "This client made no request with that ID.",
                Some(REQUEST_FIELD),
                json!({"resource": "request"}),
            )
        })?;
    let failures = failures_of(&row)?;
    to_map(&ClientRequest {
        decision: decision_of(&row)?,
        request_id: row.request_id,
        kind: row.kind,
        state: row.state,
        created_at: to_time(row.created_at),
        expires_at: to_time(row.expires_at),
        ended_at: row.ended_at.map(to_time),
        failures,
        note: row.note,
    })
}

/// `request.pending`, on the approval endpoint: every pending request, oldest first, with the
/// name its requester's enrollment gave it.
pub(crate) async fn pending(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let _: RequestPendingParams = parse_params(params)?;
    let now = shared.now_ms();
    let held = Arc::clone(shared);
    let requests = shared
        .with_store(move |store| {
            store.settle_expired_requests(now).map_err(store_error)?;
            held.typed_secrets.prune(store, now);
            let rows = store.pending_requests(now).map_err(store_error)?;
            let records = store.records().map_err(store_error)?;
            let chain = ChainView::new(&records);
            let mut requests = Vec::with_capacity(rows.len());
            for row in rows {
                let name = match chain.enrollment(&row.principal_id) {
                    Some(enrollment) => enrollment.payload.name,
                    None => store
                        .principal(&row.principal_id)
                        .map_err(store_error)?
                        .map(|principal| principal.name)
                        .unwrap_or_default(),
                };
                requests.push(PendingRequest {
                    decision: decision_of(&row)?,
                    request_id: row.request_id,
                    requester: Requester {
                        principal_id: row.principal_id,
                        name,
                    },
                    kind: row.kind,
                    created_at: to_time(row.created_at),
                });
            }
            Ok::<_, Box<ProtocolError>>(requests)
        })
        .await
        .map_err(internal)??;
    to_map(&RequestPendingResult { requests })
}

/// `decision.decline_request`: a pending request declined, with the person's note when they left
/// one. Nothing is appended and no presence is needed.
pub(crate) async fn decline(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionDeclineRequestParams = parse_params(params)?;
    if let Some(note) = &params.note
        && (note.is_empty() || note.len() > MAX_NOTE_BYTES)
    {
        return Err(invalid(
            "/params/note",
            "A note is between 1 and 16384 bytes of UTF-8.",
        ));
    }
    let now = shared.now_ms();
    let request_id = params.request_id.clone();
    let held = Arc::clone(shared);
    let moved = shared
        .with_store(move |store| {
            store.settle_expired_requests(now)?;
            let moved = store.decline_request(&request_id, params.note.as_deref(), now);
            // A typed value is dropped with its request.
            held.typed_secrets.prune(store, now);
            moved
        })
        .await
        .map_err(internal)?
        .map_err(store_error)?;
    if !moved {
        return Err(not_pending());
    }
    to_map(&DecisionDeclineRequestResult {
        request_id: params.request_id,
        state: DeclinedState::Declined,
        decided_at: to_time(now),
    })
}
