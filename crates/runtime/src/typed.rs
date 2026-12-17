//! Secret values typed into the command line (`ARCHITECTURE.md` section 8.4;
//! `spec/protocol/operations.md`, `secret.add`; `spec/policy/decisions.md`,
//! `decision.secret_add`).
//!
//! A person who uses only the command line pipes a value into `overcoil secret add <slot>`. The
//! client's `secret.add` records a request that holds the slot alone; the value stays in this
//! runtime's memory, keyed by the request's ID, and nowhere else: not the request record, the
//! deduplication table, a log line, a result or an error. The person saves it in the app with
//! one presence assertion bound to the request and the slot, and the value is dropped then, or
//! when the request is declined, expires or its requester is revoked. A runtime that starts
//! holds no value, so it ends every pending request of the kind as expired.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value};

use overcoil_protocol::decisions::{
    DecisionSecretAddParams, DecisionSecretAddResult, DecisionSecretSetResult, SecretAddChallenge,
    SecretDecision,
};
use overcoil_protocol::envelope::{ProtocolError, Request};
use overcoil_protocol::ops::{ClientRequestKind, ClientRequestState, SecretAddParams};
use overcoil_store::instant::to_time;
use overcoil_store::keys::SecretValue;
use overcoil_store::open::Store;
use overcoil_store::secrets::Answered;

use crate::decisions::{checked_presence, internal, invalid, to_map};
use crate::ops::{Answer, Caller, answer, parse_params};
use crate::presence;
use crate::requests::{self, Answering};
use crate::secrets;
use crate::server::Shared;

/// The values typed into the command line that wait for the person, by request ID.
#[derive(Default)]
pub(crate) struct Held {
    values: Mutex<BTreeMap<String, SecretValue>>,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("requests", &self.count())
            .finish()
    }
}

impl Held {
    fn values(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, SecretValue>> {
        self.values.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds `value` for the request, in place of any it held.
    fn hold(&self, request_id: &str, value: SecretValue) {
        self.values().insert(request_id.to_owned(), value);
    }

    fn get(&self, request_id: &str) -> Option<SecretValue> {
        self.values().get(request_id).cloned()
    }

    fn drop_value(&self, request_id: &str) {
        self.values().remove(request_id);
    }

    /// How many values are held.
    pub(crate) fn count(&self) -> usize {
        self.values().len()
    }

    /// Drops every value whose request is no longer pending or is past its expiry.
    pub(crate) fn prune(&self, store: &Store, now: i64) {
        let mut values = self.values();
        values.retain(|request_id, _| {
            matches!(
                store.client_request(request_id),
                Ok(Some(row)) if row.state == ClientRequestState::Pending && row.expires_at >= now
            )
        });
    }
}

/// Drops the values whose request ended, with the store held, when any is held.
pub(crate) async fn prune_now(shared: &Arc<Shared>) {
    if shared.typed_secrets.count() == 0 {
        return;
    }
    let now = shared.now_ms();
    let held = Arc::clone(shared);
    if let Err(error) = shared
        .with_store(move |store| held.typed_secrets.prune(store, now))
        .await
    {
        eprintln!(
            "overcoil-runtime: dropping the typed secret values of ended requests failed: {error}"
        );
        shared.log.failed(crate::runtime_log::Failure::Housekeeping(
            crate::runtime_log::Housekeeping::TypedSecrets,
        ));
    }
}

/// `secret.add`: the request for the slot, recorded as `request.create` records one, and the
/// value held in memory under its ID. A pending request of the same principal for the same slot
/// answers, and holds the new value in place of the one before.
pub async fn secret_add(shared: &Arc<Shared>, caller: &Caller, request: &Request) -> Answer {
    answer(add(shared, caller, &request.params).await)
}

async fn add(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let SecretAddParams { slot, value } = parse_params(params)?;
    secrets::named_slot_at(&slot, "/params/slot")?;
    secrets::checked_value(&value)?;
    let text = requests::decision_text(&SecretDecision { slot })?;
    let made = requests::record(shared, caller, ClientRequestKind::SecretAdd, text).await?;
    let request_id = made
        .get("request_id")
        .and_then(Value::as_str)
        .ok_or_else(|| internal("a request with no ID".to_owned()))?;
    shared
        .typed_secrets
        .hold(request_id, SecretValue::new(value));
    Ok(made)
}

fn answering(request_id: &str, decision: &SecretDecision) -> Result<Answering, Box<ProtocolError>> {
    Ok(Answering {
        request_id: request_id.to_owned(),
        kind: ClientRequestKind::SecretAdd,
        decision_json: requests::decision_text(decision)?,
    })
}

/// `decision.secret_add`: the request checked and its value found, the assertion checked, then
/// the slot saved as an import saves one, the request decided and the value dropped.
pub(crate) async fn decide(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let DecisionSecretAddParams {
        request_id,
        decision,
        presence: assertion,
    } = parse_params(params)?;
    secrets::named_slot_at(&decision.slot, "/params/decision/slot")?;
    let answering = answering(&request_id, &decision)?;
    let fingerprint = presence::add_fingerprint(&SecretAddChallenge {
        request_id: request_id.clone(),
        decision: decision.clone(),
    });
    let owner = Arc::clone(shared);
    let now = shared.now_ms();
    shared
        .with_store(move |store: &mut Store| {
            answering.check(store, now)?;
            let value = owner
                .typed_secrets
                .get(&request_id)
                .ok_or_else(requests::not_pending)?;
            let required = crate::presence_settings::asked(
                store,
                overcoil_protocol::presence::PresenceDecision::Secrets,
            )?;
            let challenge = checked_presence(
                &owner,
                store,
                required,
                assertion.as_ref(),
                &fingerprint,
                now,
            )?;
            crate::secrets::revoke_for_replacement(&owner, store, &[decision.slot.as_str()], now)?;
            let answered = Answered {
                request_id: &request_id,
                failures_json: None,
            };
            let mut saved = store
                .import_secrets(
                    &[(decision.slot, value)],
                    answered,
                    challenge.as_deref(),
                    now,
                )
                .map_err(|refusal| crate::imports::refused(&owner.log, refusal))?;
            owner.typed_secrets.drop_value(&request_id);
            let set = saved
                .pop()
                .ok_or_else(|| internal("a saved slot that answered none".to_owned()))?;
            to_map(&DecisionSecretAddResult {
                request_id,
                saved: DecisionSecretSetResult {
                    slot: set.row.slot,
                    replaced: set.replaced,
                    created_at: to_time(set.row.created_at),
                    rotated_at: to_time(set.row.rotated_at),
                },
                decided_at: to_time(now),
            })
        })
        .await
        .map_err(internal)?
}

/// `decision.challenge` for a typed value: every check the decision makes but presence, then a
/// challenge bound to the request and its slot.
pub(crate) async fn challenge(
    shared: &Arc<Shared>,
    named: SecretAddChallenge,
    value: String,
    now: i64,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    const AT: &str = "/params/secret_add/request_id";
    secrets::named_slot_at(&named.decision.slot, "/params/secret_add/decision/slot")?;
    let answering = answering(&named.request_id, &named.decision)?;
    let owner = Arc::clone(shared);
    let request_id = named.request_id.clone();
    shared
        .with_store(move |store| {
            answering.check(store, now)?;
            match owner.typed_secrets.get(&request_id) {
                Some(_) => Ok(()),
                None => Err(requests::not_pending()),
            }
        })
        .await
        .map_err(internal)?
        .map_err(|mut refusal| {
            if refusal.field.as_deref() == Some("/params/request_id") {
                refusal.field = Some(AT.to_owned());
            }
            refusal
        })?;
    crate::imports::issue_challenge(shared, presence::add_fingerprint(&named), value, now).await
}

/// The refusal `request.create` gives a request of kind `secret_add`, which carries no value.
pub(crate) fn not_by_request_create() -> Box<ProtocolError> {
    invalid(
        "/params/kind",
        "A value typed into the command line is asked for with secret.add, which carries it.",
    )
}
