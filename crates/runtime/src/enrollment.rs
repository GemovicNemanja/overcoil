//! Client enrollment and revocation (`spec/protocol/principals.md`, `spec/policy/decisions.md`).
//!
//! A client asks on the protocol endpoint: `client.enroll.begin` creates a pending principal with
//! the capability set `spec/protocol/capabilities.json` proposes for its claimed kind, and
//! `client.enroll.status` tells the holder of the pending key where the request stands. The app
//! begins Raycast's and the agent hosts' enrollments the same way on the approval endpoint, for
//! those kinds and names only, so no client has to reach the runtime first. The person answers on the approval
//! endpoint only: `client.pending` reads the requests with their
//! pairing codes, `decision.enroll_client` appends a `client_enrollment` with presence and
//! settles the request in the same transaction, `decision.reject_client` rejects it, and
//! `decision.revoke_client` appends a `revocation` and closes the principal's sessions.
//!
//! Nothing a client claims decides anything here: the kind picks the proposed set, and only the
//! capabilities and writable roots the person approved reach the chain.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use overcoil_protocol::capabilities;
use overcoil_protocol::decisions::{
    ClientPendingParams, ClientPendingResult, DecisionEnrollClientParams,
    DecisionEnrollClientResult, DecisionRejectClientParams, DecisionRejectClientResult,
    DecisionRevokeClientParams, DecisionRevokeClientResult, EnrollmentDecision, MAX_NOTE_BYTES,
    PendingEnrollment, RejectedState,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    Capability, CapabilityGrantEntry, ClientEnrollBeginParams, ClientEnrollBeginResult,
    ClientEnrollStatusParams, ClientEnrollStatusResult, ClientEntry, ClientKind, ClientListParams,
    EnrollmentProgress, EnrollmentState, Principal,
};
use overcoil_store::chain::{ChainRecord, StoreError};
use overcoil_store::enrollments::{BeginRefusal, ENROLLMENT_LIFETIME_MS, EnrollmentRow};
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    CapabilityGrant, ClientEnrollment, Payload, PayloadKind, Revocation, RevocationSubject,
    RunningFlowsFinish,
};
use overcoil_store::runs::PrincipalRow;

use crate::auth;
use crate::base64;
use crate::chain::ChainView;
use crate::decisions::{
    checked_presence, internal, invalid, invalidate_after, store_error, to_map,
};
use crate::error;
use crate::ids;
use crate::ops::{Answer, Caller, Paging, answer, parse_params};
use crate::platform;
use crate::presence;
use crate::server::Shared;
use crate::session::APP_PRINCIPAL_ID;

/// The name reserved for the app principal (`spec/protocol/principals.md`).
pub const RESERVED_NAME: &str = "app";

/// The most bytes a client's claimed information takes, serialized.
pub const MAX_CLAIMED_INFO_BYTES: usize = 4096;

/// The longest `client.enroll.status` holds its answer.
pub const MAX_WAIT_MS: u64 = 30_000;

/// The pairing code's alphabet: Crockford base32 in upper case, without I, L, O and U.
const PAIRING_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A principal name: a lowercase letter, then up to 31 lowercase letters, digits or hyphens.
pub fn is_principal_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// A pairing code from five random bytes: eight characters of five bits each, as `XXXX-XXXX`.
pub fn pairing_code(random: &[u8; 5]) -> String {
    let mut value = random
        .iter()
        .fold(0u64, |value, byte| (value << 8) | u64::from(*byte));
    let mut chars = [b'0'; 8];
    for slot in chars.iter_mut().rev() {
        *slot = PAIRING_ALPHABET[(value & 31) as usize];
        value >>= 5;
    }
    let text = String::from_utf8_lossy(&chars).into_owned();
    format!("{}-{}", &text[..4], &text[4..])
}

pub(crate) fn random_id(prefix: &str, now_ms: i64) -> Result<String, Box<ProtocolError>> {
    let mut random = [0u8; 10];
    platform::random_bytes(&mut random).map_err(|e| internal(e.to_string()))?;
    Ok(ids::encode(prefix, now_ms, &random))
}

fn not_found(resource: &str, field: &str) -> Box<ProtocolError> {
    error::error(
        "not_found",
        format!("No {resource} has that ID."),
        Some(field),
        json!({"resource": resource}),
    )
}

/// The refusal a principal gets while no enrollment record names it: its request awaits the
/// person, was rejected or expired, or there is none.
pub fn not_enrolled_yet(request: Option<&EnrollmentRow>) -> Box<ProtocolError> {
    match request.map(|row| row.state) {
        Some(EnrollmentProgress::AwaitingPerson) => {
            let row = request.map(|row| (row.enrollment_id.clone(), row.expires_at));
            let (enrollment_id, expires_at) = row.unwrap_or_default();
            error::error(
                "enrollment_pending",
                "This client\u{2019}s enrollment awaits the person\u{2019}s decision in Overcoil.",
                None,
                json!({"enrollment_id": enrollment_id, "expires_at": to_time(expires_at)}),
            )
        }
        Some(EnrollmentProgress::Rejected) => error::simple(
            "enrollment_rejected",
            "The person rejected this client\u{2019}s enrollment.",
        ),
        Some(EnrollmentProgress::Expired) => error::simple(
            "enrollment_expired",
            "This client\u{2019}s enrollment expired before the person decided.",
        ),
        Some(EnrollmentProgress::Approved) | None => error::error(
            "client_not_enrolled",
            "No enrolled client has that ID.",
            None,
            json!({"reason": "unknown_principal"}),
        ),
    }
}

fn store_failed(error: String) -> Box<ProtocolError> {
    internal(error)
}

/// The capabilities an enrollment request proposed, from the principal object it stored.
fn proposed_capabilities(row: &EnrollmentRow) -> Result<Vec<Capability>, Box<ProtocolError>> {
    serde_json::from_str::<Principal>(&row.proposed_json)
        .map(|principal| principal.capabilities)
        .map_err(|e| internal(format!("a stored proposal does not read: {e}")))
}

fn claimed_info(row: &PrincipalRow) -> Map<String, Value> {
    serde_json::from_str(&row.claimed_info_json).unwrap_or_default()
}

// The protocol endpoint.

/// `client.enroll.begin`: a pending principal for a greeted, unauthenticated session.
pub async fn begin(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: ClientEnrollBeginParams = parse_params(params)?;
    if !is_principal_name(&params.name) {
        return Err(invalid(
            "/params/name",
            "A name is a lowercase letter, then up to 31 lowercase letters, digits or hyphens.",
        ));
    }
    if params.name == RESERVED_NAME {
        return Err(invalid(
            "/params/name",
            "The name app is reserved for Overcoil\u{2019}s own app.",
        ));
    }
    if params.kind == ClientKind::App {
        return Err(invalid(
            "/params/kind",
            "A client enrolls as cli, mcp or raycast; the app is never enrolled.",
        ));
    }
    if !(1..=80).contains(&params.display_name.chars().count()) {
        return Err(invalid(
            "/params/display_name",
            "A display name has 1 to 80 characters.",
        ));
    }
    if !(1..=64).contains(&params.client_version.chars().count()) {
        return Err(invalid(
            "/params/client_version",
            "A version has 1 to 64 characters.",
        ));
    }
    let claimed_info_json = serde_json::to_string(&params.claimed_info)
        .map_err(|e| internal(format!("claimed_info: {e}")))?;
    if claimed_info_json.len() > MAX_CLAIMED_INFO_BYTES {
        return Err(error::error(
            "too_large",
            "The claimed information is larger than a client may store.",
            Some("/params/claimed_info"),
            json!({"limit": MAX_CLAIMED_INFO_BYTES, "unit": "bytes"}),
        ));
    }
    let key: [u8; 32] = base64::decode_url(&params.key)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| invalid("/params/key", "The key is 32 bytes in base64url."))?;
    let proposed = capabilities::proposed(params.kind).map_err(|e| internal(e.to_string()))?;
    let now = shared.now_ms();
    let principal_id = random_id("prn_", now)?;
    let enrollment_id = random_id("enr_", now)?;
    let mut code = [0u8; 5];
    platform::random_bytes(&mut code).map_err(|e| internal(e.to_string()))?;
    let pairing_code = pairing_code(&code);
    let proposal = Principal {
        principal_id: principal_id.clone(),
        name: params.name.clone(),
        kind: params.kind,
        display_name: params.display_name.clone(),
        capabilities: proposed.clone(),
        writable_roots: Vec::new(),
    };
    let row = PrincipalRow {
        principal_id: principal_id.clone(),
        name: params.name.clone(),
        kind: params.kind,
        display_name: params.display_name,
        client_version: params.client_version,
        claimed_info_json,
        key,
        created_at: now,
    };
    let mut request = EnrollmentRow {
        enrollment_id: enrollment_id.clone(),
        principal_id: principal_id.clone(),
        pairing_code: pairing_code.clone(),
        proposed_json: serde_json::to_string(&proposal).map_err(|e| internal(e.to_string()))?,
        state: EnrollmentProgress::AwaitingPerson,
        begun_at: now,
        expires_at: now + ENROLLMENT_LIFETIME_MS,
        decided_at: None,
        note: None,
    };
    let (begun, expires_at) = shared
        .with_store(move |store| {
            request.expires_at = now + lifetime_ms(store)?;
            let records = store.records()?;
            let enrolled = ChainView::new(&records).enrolled_names();
            store
                .begin_enrollment(&row, &request, &enrolled, now)
                .map(|begun| (begun, request.expires_at))
        })
        .await
        .map_err(store_failed)?
        .map_err(store_error)?;
    match begun {
        // A new page joins Needs you, which the helper says (`ARCHITECTURE.md` §9.5).
        Ok(()) => shared.needs_you_changed(),
        Err(BeginRefusal::TooMany) => {
            return Err(error::simple(
                "too_many_enrollments",
                "Too many enrollments await the person; try again once some are decided.",
            ));
        }
        Err(BeginRefusal::NameInUse) => {
            return Err(error::error(
                "already_exists",
                "An enrolled or pending client already has that name.",
                Some("/params/name"),
                json!({"revision": null}),
            ));
        }
    }
    to_map(&ClientEnrollBeginResult {
        enrollment_id,
        principal_id,
        pairing_code,
        expires_at: to_time(expires_at),
        state: EnrollmentProgress::AwaitingPerson,
        proposed_capabilities: proposed,
    })
}

/// How long a new enrollment waits for the person: `connections.enrollment_minutes` in force on
/// the chain. A chain the store can't read fails the begin.
fn lifetime_ms(store: &Store) -> Result<i64, StoreError> {
    let minutes = crate::settings_file::safety::in_force(
        &store.records()?,
        ENROLLMENT_MINUTES,
        &crate::settings_file::resolve::Context::default(),
    );
    Ok(match minutes {
        Some(overcoil_protocol::settings::SettingValue::Integer(minutes)) => {
            minutes.saturating_mul(60_000)
        }
        _ => ENROLLMENT_LIFETIME_MS,
    })
}

/// The safety key that bounds how long an enrollment waits (`spec/storage/settings.json`).
pub const ENROLLMENT_MINUTES: &str = "connections.enrollment_minutes";

/// The kinds and names the app may begin an enrollment for on the approval endpoint: Raycast's,
/// the two agent hosts' MCP servers, each under the name its server selects with `--client`, and
/// the Stream Deck plugin's.
pub const APP_BEGUN: [(ClientKind, &str); 4] = [
    (ClientKind::Raycast, "raycast"),
    (ClientKind::Mcp, "claude-code"),
    (ClientKind::Mcp, "codex"),
    (ClientKind::StreamDeck, "stream-deck"),
];

/// `client.enroll.begin` from the app principal on the approval endpoint: Raycast's enrollment,
/// which the app begins because no Raycast process reaches the runtime, and an agent host's,
/// which the app begins from the host's Connect so the person never starts a session first
/// (`spec/protocol/principals.md`, connecting a client in the app). Refused in integrity lockdown
/// before its parameters are read, as a decision is, since it writes; then a kind no pair of
/// [`APP_BEGUN`] holds is refused at `/params/kind`, and a name its kind's pairs don't hold at
/// `/params/name`. Otherwise it is the client's begin: the same pending principal, proposed set,
/// pairing code, expiry and limits. The request grants nothing until the person's
/// `decision.enroll_client` with presence.
pub async fn begin_for_app(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let integrity = shared
        .with_store(|store| store.integrity())
        .await
        .map_err(internal)?;
    crate::gates::integrity(integrity)?;
    let parsed: ClientEnrollBeginParams = parse_params(params)?;
    if !APP_BEGUN.iter().any(|(kind, _)| *kind == parsed.kind) {
        return Err(invalid(
            "/params/kind",
            "The app begins an enrollment for Raycast, Claude Code, Codex or Stream Deck only.",
        ));
    }
    if !APP_BEGUN
        .iter()
        .any(|(kind, name)| *kind == parsed.kind && *name == parsed.name)
    {
        return Err(invalid(
            "/params/name",
            "The app begins an enrollment under the names raycast, claude-code, codex or stream-deck only, each with its own kind.",
        ));
    }
    begin(shared, params).await
}

/// `client.enroll.status`: where a request stands, for the holder of its pending key, proven
/// over the session's ID and the challenge its hello gave. With `wait_ms` the answer is held
/// while the request awaits the person.
pub async fn status(
    shared: &Arc<Shared>,
    session_id: &str,
    challenge: Option<Vec<u8>>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: ClientEnrollStatusParams = parse_params(params)?;
    let wait_ms = params.wait_ms.unwrap_or(0);
    if wait_ms > MAX_WAIT_MS {
        return Err(invalid(
            "/params/wait_ms",
            "A status waits at most 30000 milliseconds.",
        ));
    }
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
    loop {
        // Registered before the read, so a decision between the read and the wait still wakes it.
        let decided = shared.enrollments.notified();
        tokio::pin!(decided);
        decided.as_mut().enable();
        let now = shared.now_ms();
        let enrollment_id = params.enrollment_id.clone();
        let principal_id = params.principal_id.clone();
        let (request, row, records) = shared
            .with_store(move |store| {
                store.settle_expired_enrollments(now)?;
                let request = store.enrollment(&enrollment_id)?;
                let row = store.principal(&principal_id)?;
                let records = store.records()?;
                Ok::<_, StoreError>((request, row, records))
            })
            .await
            .map_err(store_failed)?
            .map_err(store_error)?;
        let (Some(request), Some(row)) = (request, row) else {
            return Err(not_found("enrollment", "/params/enrollment_id"));
        };
        if request.principal_id != params.principal_id {
            return Err(not_found("enrollment", "/params/enrollment_id"));
        }
        let proven = challenge.as_ref().is_some_and(|challenge| {
            auth::verify_proof(
                &row.key,
                session_id,
                &params.principal_id,
                challenge,
                &params.proof,
            )
        });
        if !proven {
            return Err(error::simple(
                "authentication_failed",
                "The proof doesn\u{2019}t verify.",
            ));
        }
        let waiting = request.state == EnrollmentProgress::AwaitingPerson;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if waiting && !remaining.is_zero() {
            // The request's own expiry is on the runtime's clock, so the wait wakes at least
            // once a second to read it again.
            let slice = remaining.min(Duration::from_secs(1));
            let _ = tokio::time::timeout(slice, decided).await;
            continue;
        }
        let principal = match request.state {
            EnrollmentProgress::Approved => ChainView::new(&records)
                .latest_enrollment(&params.principal_id)
                .map(|current| enrolled_principal(&current.payload, &row)),
            _ => None,
        };
        return to_map(&ClientEnrollStatusResult {
            state: request.state,
            expires_at: to_time(request.expires_at),
            principal,
            note: request.note,
        });
    }
}

/// The principal an enrollment record makes, with the display name its row holds.
pub(crate) fn enrolled_principal(enrollment: &ClientEnrollment, row: &PrincipalRow) -> Principal {
    Principal {
        principal_id: enrollment.principal_id.clone(),
        name: enrollment.name.clone(),
        kind: enrollment.client_kind,
        display_name: row.display_name.clone(),
        capabilities: enrollment.capabilities.clone(),
        writable_roots: enrollment.writable_roots.clone(),
    }
}

/// `client.list`: enrolled, pending and revoked principals, by creation time, then ID.
pub async fn client_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: ClientListParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let paging = match Paging::read(
        caller,
        "client.list",
        &json!({"states": params.states}),
        params.page.as_ref(),
    ) {
        Ok(paging) => paging,
        Err(e) => return answer(Err(e)),
    };
    let now = shared.now_ms();
    let read = shared
        .with_store(move |store| {
            store.settle_expired_enrollments(now)?;
            let records = store.records()?;
            let mut rows = Vec::new();
            for row in store.principals()? {
                let request = store.enrollment_of(&row.principal_id)?;
                rows.push((row, request));
            }
            Ok::<_, StoreError>((records, rows))
        })
        .await;
    let (records, rows) = match read
        .map_err(store_failed)
        .and_then(|r| r.map_err(store_error))
    {
        Ok(read) => read,
        Err(e) => return answer(Err(e)),
    };
    let chain = ChainView::new(&records);
    let mut items = Vec::new();
    for (row, request) in rows {
        if row.principal_id == APP_PRINCIPAL_ID {
            continue;
        }
        let entry = match chain.latest_enrollment(&row.principal_id) {
            Some(current) => {
                let enrollment = current.payload;
                // While enrolled, the capabilities granted apart in force join the set.
                let grants = chain.grants_in_force(&row.principal_id);
                ClientEntry {
                    principal_id: row.principal_id.clone(),
                    name: enrollment.name,
                    kind: enrollment.client_kind,
                    display_name: row.display_name.clone(),
                    state: if chain.principal_revoked(&row.principal_id) {
                        EnrollmentState::Revoked
                    } else {
                        EnrollmentState::Enrolled
                    },
                    capabilities: chain
                        .capabilities_in_force(&row.principal_id)
                        .unwrap_or(enrollment.capabilities),
                    capability_grants: grants
                        .into_iter()
                        .map(|grant| CapabilityGrantEntry {
                            capability: grant.payload.capability,
                            recorded_at: grant.recorded_at,
                        })
                        .collect(),
                    writable_roots: enrollment.writable_roots,
                    created_at: to_time(row.created_at),
                    last_seen_at: shared.last_seen(&row.principal_id).map(to_time),
                    claimed_info: claimed_info(&row),
                }
            }
            None => match request {
                Some(request) if request.state == EnrollmentProgress::AwaitingPerson => {
                    let capabilities = match proposed_capabilities(&request) {
                        Ok(capabilities) => capabilities,
                        Err(e) => return answer(Err(e)),
                    };
                    ClientEntry {
                        principal_id: row.principal_id.clone(),
                        name: row.name.clone(),
                        kind: row.kind,
                        display_name: row.display_name.clone(),
                        state: EnrollmentState::Pending,
                        capabilities,
                        capability_grants: Vec::new(),
                        writable_roots: Vec::new(),
                        created_at: to_time(row.created_at),
                        last_seen_at: None,
                        claimed_info: claimed_info(&row),
                    }
                }
                _ => continue,
            },
        };
        if params
            .states
            .as_ref()
            .is_none_or(|states| states.contains(&entry.state))
        {
            items.push(entry);
        }
    }
    answer(to_map(&paging.take(items)))
}

// The approval endpoint.

/// `client.pending`: every request awaiting the person, oldest first.
pub async fn pending(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let _: ClientPendingParams = parse_params(params)?;
    let now = shared.now_ms();
    let rows = shared
        .with_store(move |store| {
            store.settle_expired_enrollments(now)?;
            store.pending_enrollments(now)
        })
        .await
        .map_err(store_failed)?
        .map_err(store_error)?;
    let mut enrollments = Vec::with_capacity(rows.len());
    for (request, row) in rows {
        enrollments.push(PendingEnrollment {
            proposed_capabilities: proposed_capabilities(&request)?,
            enrollment_id: request.enrollment_id,
            principal_id: row.principal_id.clone(),
            name: row.name.clone(),
            kind: row.kind,
            display_name: row.display_name.clone(),
            client_version: row.client_version.clone(),
            claimed_info: claimed_info(&row),
            pairing_code: request.pairing_code,
            begun_at: to_time(request.begun_at),
            expires_at: to_time(request.expires_at),
        });
    }
    to_map(&ClientPendingResult { enrollments })
}

/// A request the person may still decide, checked in the order `spec/policy/decisions.md`
/// gives: the reference, then its state.
fn pending_request(
    store: &mut Store,
    records: &[ChainRecord],
    enrollment_id: &str,
    field: &str,
    now: i64,
) -> Result<(EnrollmentRow, PrincipalRow), Box<ProtocolError>> {
    store.settle_expired_enrollments(now).map_err(store_error)?;
    let request = store
        .enrollment(enrollment_id)
        .map_err(store_error)?
        .ok_or_else(|| not_found("enrollment", field))?;
    match request.state {
        EnrollmentProgress::AwaitingPerson => {}
        EnrollmentProgress::Approved
            if ChainView::new(records).principal_revoked(&request.principal_id) =>
        {
            return Err(error::simple(
                "client_revoked",
                "The person already enrolled this client and then revoked it.",
            ));
        }
        EnrollmentProgress::Approved => {
            return Err(error::error(
                "already_exists",
                "The person already enrolled this client.",
                Some(field),
                json!({"revision": null}),
            ));
        }
        state => return Err(not_enrolled_yet(Some(&EnrollmentRow { state, ..request }))),
    }
    let row = store
        .principal(&request.principal_id)
        .map_err(store_error)?
        .ok_or_else(|| internal("an enrollment of a missing principal".to_owned()))?;
    Ok((request, row))
}

/// The `client_enrollment` a decision appends, built from the request and the chain as they are
/// now (`spec/policy/decisions.md`).
pub fn build_enrollment(
    store: &mut Store,
    records: &[ChainRecord],
    decision: &EnrollmentDecision,
    now: i64,
) -> Result<(ClientEnrollment, PrincipalRow), Box<ProtocolError>> {
    build_enrollment_beside(store, records, decision, None, now)
}

/// [`build_enrollment`] for an enrollment appended in the same decision as the registration of
/// `registering`, which its writable roots may name beside the roots the chain registers
/// (`spec/policy/decisions.md`, `decision.setup`).
pub fn build_enrollment_beside(
    store: &mut Store,
    records: &[ChainRecord],
    decision: &EnrollmentDecision,
    registering: Option<&str>,
    now: i64,
) -> Result<(ClientEnrollment, PrincipalRow), Box<ProtocolError>> {
    if !is_principal_name(&decision.name) {
        return Err(invalid(
            "/params/decision/name",
            "A name is a lowercase letter, then up to 31 lowercase letters, digits or hyphens.",
        ));
    }
    if decision.name == RESERVED_NAME {
        return Err(invalid(
            "/params/decision/name",
            "The name app is reserved for Overcoil\u{2019}s own app.",
        ));
    }
    let (request, row) = pending_request(
        store,
        records,
        &decision.enrollment_id,
        "/params/decision/enrollment_id",
        now,
    )?;
    let grantable = capabilities::proposed(row.kind).map_err(|e| internal(e.to_string()))?;
    let unique = decision
        .capabilities
        .iter()
        .enumerate()
        .all(|(index, capability)| !decision.capabilities[..index].contains(capability));
    if !unique || decision.capabilities.iter().any(|c| !grantable.contains(c)) {
        return Err(invalid(
            "/params/decision/capabilities",
            "The capabilities narrow the set proposed for the client\u{2019}s kind and never widen it.",
        ));
    }
    // The person may rename the client, onto a name no other enrolled or pending principal holds.
    let pending_names: Vec<String> = store
        .pending_enrollments(now)
        .map_err(store_error)?
        .into_iter()
        .filter(|(_, other)| other.principal_id != row.principal_id)
        .map(|(_, other)| other.name)
        .collect();
    if ChainView::new(records)
        .enrolled_names()
        .contains(&decision.name)
        || pending_names.contains(&decision.name)
    {
        return Err(error::error(
            "already_exists",
            "An enrolled or pending client already has that name.",
            Some("/params/decision/name"),
            json!({"revision": null}),
        ));
    }
    let registered: Vec<String> = ChainView::new(records)
        .roots()
        .into_iter()
        .map(|root| root.payload.root_id)
        .chain(registering.map(str::to_owned))
        .collect();
    for (index, root) in decision.writable_roots.iter().enumerate() {
        let field = format!("/params/decision/writable_roots/{index}");
        if decision.writable_roots[..index].contains(root) {
            return Err(invalid(&field, "A root is named once."));
        }
        if !registered.contains(root) {
            return Err(error::error(
                "not_found",
                format!("No registered root has the ID {root}."),
                Some(&field),
                json!({"resource": "root"}),
            ));
        }
    }
    for (index, capability) in decision.grants.iter().enumerate() {
        let field = format!("/params/decision/grants/{index}");
        if decision.grants[..index].contains(capability) {
            return Err(invalid(&field, "A capability is granted once."));
        }
        let entry =
            capabilities::granted_apart(*capability).map_err(|e| internal(e.to_string()))?;
        if !entry.is_some_and(|entry| entry.qualifies(row.kind, &decision.capabilities)) {
            return Err(invalid(
                &field,
                "Only a capability granted apart that the client\u{2019}s kind can hold, and whose requirements the enrollment holds, is granted with it.",
            ));
        }
    }
    Ok((
        ClientEnrollment {
            capabilities: decision.capabilities.clone(),
            client_kind: row.kind,
            enrollment_id: request.enrollment_id,
            name: decision.name.clone(),
            principal_id: row.principal_id.clone(),
            writable_roots: decision.writable_roots.clone(),
        },
        row,
    ))
}

/// The records `decision.enroll_client` appends, in order: the `client_enrollment`, then a
/// `capability_grant` for each capability granted apart the decision grants with it, which its
/// one presence assertion covers (`spec/policy/presence.md`, the decision fingerprint).
pub fn enrollment_payloads(enrollment: &ClientEnrollment, grants: &[Capability]) -> Vec<Payload> {
    std::iter::once(Payload::ClientEnrollment(enrollment.clone()))
        .chain(grants.iter().map(|capability| {
            Payload::CapabilityGrant(CapabilityGrant {
                capability: *capability,
                principal_id: enrollment.principal_id.clone(),
            })
        }))
        .collect()
}

/// `decision.enroll_client`: the `client_enrollment` appended with its presence assertion, with
/// a `capability_grant` for each capability granted apart it grants, and the request settled
/// `approved` in the same transaction.
pub async fn enroll(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionEnrollClientParams = parse_params(params)?;
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let result = shared
        .with_store(move |store| {
            let records = store.records().map_err(store_error)?;
            let (enrollment, row) = build_enrollment(store, &records, &params.decision, now)?;
            let payloads = enrollment_payloads(&enrollment, &params.decision.grants);
            let fingerprint = presence::decisions_fingerprint(&payloads);
            // A capability granted with the connection keeps the presence its own grant takes,
            // so turning off the connection's Touch ID never grants one without it.
            let mut required = presence::requires_presence(PayloadKind::ClientEnrollment, false)
                && crate::presence_settings::asked(
                    store,
                    overcoil_protocol::presence::PresenceDecision::ConnectClient,
                )?;
            for capability in &params.decision.grants {
                required = required || crate::presence_settings::grant_asked(store, *capability)?;
            }
            let challenge = checked_presence(
                &owner,
                store,
                required,
                params.presence.as_ref(),
                &fingerprint,
                now,
            )?;
            let record = store
                .append_decision(payloads, &[], challenge.as_deref(), now)
                .map_err(|error| match error {
                    StoreError::EnrollmentNotPending { .. } => error::simple(
                        "enrollment_expired",
                        "This client\u{2019}s enrollment expired before the person decided.",
                    ),
                    other => store_error(other),
                })?
                .into_iter()
                .next()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            let mut principal = enrolled_principal(&enrollment, &row);
            for capability in &params.decision.grants {
                if !principal.capabilities.contains(capability) {
                    principal.capabilities.push(*capability);
                }
            }
            Ok::<_, Box<ProtocolError>>(DecisionEnrollClientResult {
                seq: record.seq,
                recorded_at: record.recorded_at,
                principal,
                decision_fingerprint: fingerprint,
            })
        })
        .await
        .map_err(internal)??;
    shared.enrollments.notify_waiters();
    to_map(&result)
}

/// `decision.reject_client`: the request settled `rejected`. Nothing is appended.
pub async fn reject(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionRejectClientParams = parse_params(params)?;
    if let Some(note) = &params.note {
        if note.is_empty() {
            return Err(invalid("/params/note", "A note, when given, is not empty."));
        }
        if note.len() > MAX_NOTE_BYTES {
            return Err(error::error(
                "too_large",
                "The note is longer than a rejection carries.",
                Some("/params/note"),
                json!({"limit": MAX_NOTE_BYTES, "unit": "bytes"}),
            ));
        }
    }
    let now = shared.now_ms();
    let result = shared
        .with_store(move |store| {
            let records = store.records().map_err(store_error)?;
            let (request, _) = pending_request(
                store,
                &records,
                &params.enrollment_id,
                "/params/enrollment_id",
                now,
            )?;
            if !store
                .reject_enrollment(&request.enrollment_id, params.note.as_deref(), now)
                .map_err(store_error)?
            {
                return Err(internal(
                    "a pending enrollment could not be rejected".to_owned(),
                ));
            }
            Ok::<_, Box<ProtocolError>>(DecisionRejectClientResult {
                enrollment_id: request.enrollment_id,
                state: RejectedState::Rejected,
                decided_at: to_time(now),
            })
        })
        .await
        .map_err(internal)??;
    shared.enrollments.notify_waiters();
    to_map(&result)
}

/// `decision.revoke_client`: a `revocation` of the principal's enrollment, the confirmations its
/// runs waited on ended in the same hold on the store, and then its sessions closed.
pub async fn revoke(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionRevokeClientParams = parse_params(params)?;
    if params.principal_id == APP_PRINCIPAL_ID {
        return Err(invalid(
            "/params/principal_id",
            "The app is identified by its code signature; it has no enrollment to revoke.",
        ));
    }
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let principal_id = params.principal_id.clone();
    let running_flows = RunningFlowsFinish::recorded(params.running_flows);
    let asked_flows = params.running_flows;
    let assertion = params.presence.clone();
    let result = shared
        .with_store(move |store| {
            store.settle_expired_enrollments(now).map_err(store_error)?;
            let records = store.records().map_err(store_error)?;
            let chain = ChainView::new(&records);
            if chain.principal_revoked(&principal_id) {
                return Err(error::simple(
                    "client_revoked",
                    "The person already revoked this client.",
                ));
            }
            if chain.enrollment(&principal_id).is_none() {
                let request = store.enrollment_of(&principal_id).map_err(store_error)?;
                return Err(match request {
                    Some(request) if request.state == EnrollmentProgress::AwaitingPerson => {
                        not_enrolled_yet(Some(&request))
                    }
                    _ => not_found("client", "/params/principal_id"),
                });
            }
            let payload = Payload::Revocation(Revocation {
                capability: None,
                command_id: None,
                generation: None,
                output_folder_id: None,
                principal_id: Some(principal_id.clone()),
                root_id: None,
                running_flows,
                schedule_id: None,
                subject: RevocationSubject::ClientEnrollment,
            });
            let fingerprint = presence::asked_fingerprint(
                "revoke_client",
                &overcoil_protocol::decisions::RevokeClientDecision {
                    principal_id: principal_id.clone(),
                    running_flows: asked_flows,
                },
            );
            let challenge = crate::presence_settings::checked_when_asked(
                &owner,
                store,
                overcoil_protocol::presence::PresenceDecision::Disconnect,
                assertion.as_ref(),
                &fingerprint,
                now,
            )?;
            let record = store
                .append_decision(vec![payload], &[], challenge.as_deref(), now)
                .map_err(store_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            invalidate_after(&owner, store, now);
            Ok::<_, Box<ProtocolError>>(DecisionRevokeClientResult {
                seq: record.seq,
                recorded_at: record.recorded_at,
                principal_id,
            })
        })
        .await
        .map_err(internal)??;
    shared.close_principal_sessions(&result.principal_id).await;
    to_map(&result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_codes_have_the_schema_shape() {
        assert_eq!(pairing_code(&[0; 5]), "0000-0000");
        assert_eq!(pairing_code(&[0xff; 5]), "ZZZZ-ZZZZ");
        let code = pairing_code(&[0x12, 0x34, 0x56, 0x78, 0x9a]);
        assert_eq!(code.len(), 9);
        assert!(code.bytes().enumerate().all(|(index, b)| if index == 4 {
            b == b'-'
        } else {
            PAIRING_ALPHABET.contains(&b)
        }));
        for excluded in *b"ILOU" {
            assert!(!PAIRING_ALPHABET.contains(&excluded));
        }
    }

    #[test]
    fn principal_names_follow_the_schema_pattern() {
        for good in ["cli", "claude-code", "a", "x1-2", &"a".repeat(32)] {
            assert!(is_principal_name(good), "{good}");
        }
        for bad in ["", "Cli", "1cli", "-cli", "cli_x", "cli.x", &"a".repeat(33)] {
            assert!(!is_principal_name(bad), "{bad}");
        }
    }
}
