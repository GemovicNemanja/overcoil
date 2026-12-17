//! Secret slots (`ARCHITECTURE.md` section 8.4, `spec/policy/decisions.md` secret slots): the person
//! sets and removes a slot's value on the approval endpoint, every surface lists slots and their
//! grants with `secret.list`, and a dispatched run resolves the slots its approval grants after
//! the dispatch commit and before its spawn (`spec/policy/dispatch.md`).
//!
//! A value travels from the app's frame to the keychain item through the store, and from the
//! keychain item to the run's environment and its redaction; it never reaches a result, an
//! error, a log line or the store.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_catalogue::Catalogue;
use overcoil_format::EnvValue;
use overcoil_protocol::decisions::{
    DecisionChallengeResult, DecisionSecretRemoveParams, DecisionSecretRemoveResult,
    DecisionSecretSetParams, DecisionSecretSetResult, MAX_SECRET_BYTES,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    CatalogueState, PageParams, SecretEntry, SecretGrantEntry, SecretReferenceEntry,
};
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceChallenge};
use overcoil_store::chain::{ChainRecord, ChallengeRow};
use overcoil_store::instant::to_time;
use overcoil_store::keys::SecretValue;
use overcoil_store::open::Store;
use overcoil_store::policy::Payload;
use overcoil_store::secrets::SecretError;

use crate::chain::ChainView;
use crate::decisions::{checked_presence, internal, invalid, store_error, to_map};
use crate::error;
use crate::ops::{self, Answer, Caller, Paging, answer, parse_params};
use crate::presence;
use crate::server::Shared;

/// The `decision.challenge` member that names a `decision.secret_set`.
pub(crate) const SET_MEMBER: &str = "secret_set";
/// The `decision.challenge` member that names a `decision.secret_remove`.
pub(crate) const REMOVE_MEMBER: &str = "secret_remove";

/// The longest slot name a command can reference (`spec/format/frontmatter.schema.json`).
const MAX_SLOT_BYTES: usize = 64;

/// Whether a command can reference the slot: `^[a-z][a-z0-9_]*$`, at most 64 bytes.
pub(crate) fn referenceable(slot: &str) -> bool {
    slot.len() <= MAX_SLOT_BYTES
        && slot
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase())
        && slot
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// The approvals in force that grant the slot, by command ID and then variable, each with the
/// executable digest it covers.
pub fn grants_of(records: &[ChainRecord], slot: &str) -> Vec<SecretGrantEntry> {
    let chain = ChainView::new(records);
    let mut ids: Vec<&str> = records
        .iter()
        .filter_map(|record| match &record.payload {
            overcoil_store::policy::Payload::Admission(admission) => {
                Some(admission.command_id.as_str())
            }
            _ => None,
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let mut grants: Vec<SecretGrantEntry> = ids
        .into_iter()
        .filter_map(|id| chain.admission_in_force(id))
        .flat_map(|current| {
            let admission = current.payload;
            admission
                .secret_grants
                .iter()
                .filter(|grant| grant.slot == slot)
                .map(|grant| SecretGrantEntry {
                    command_id: admission.command_id.clone(),
                    variable: grant.variable.clone(),
                    executable_digest: admission.executable_digest.clone(),
                })
                .collect::<Vec<_>>()
        })
        .collect();
    grants.sort_by(|a, b| {
        (a.command_id.as_str(), a.variable.as_str()).cmp(&(b.command_id.as_str(), &b.variable))
    });
    grants
}

pub(crate) fn keychain_refused(
    slot: &str,
    error: &overcoil_store::keys::SecretStoreError,
) -> Box<ProtocolError> {
    error::error(
        "secret_unavailable",
        format!(
            "The keychain did not accept the value for {slot}; unlock it and try again. Nothing was changed."
        ),
        None,
        json!({"reason": error.failure.as_str(), "slot": slot}),
    )
}

/// The settings file's key that decides whether replacing a saved secret's value sends the
/// commands that use it back for approval.
pub const REPLACING_NEEDS_APPROVAL: &str = "secrets.replacing_needs_approval";

/// Sends back for approval each command whose approval in force grants one of `slots` and for
/// which `secrets.replacing_needs_approval` is true in force (`spec/storage/settings-file.md`,
/// safety values): one `revocation` of its generation in force each, appended in one
/// transaction before any value is replaced, so no command runs with a replaced value its
/// approval didn't see. A slot the store doesn't hold yet replaces nothing. A refused append
/// replaces nothing either: the caller stops before the keychain is written.
pub(crate) fn revoke_for_replacement(
    shared: &Shared,
    store: &mut Store,
    slots: &[&str],
    now: i64,
) -> Result<(), Box<ProtocolError>> {
    let mut replaced = Vec::new();
    for slot in slots {
        if store.secret_slot(slot).map_err(store_error)?.is_some() {
            replaced.push(*slot);
        }
    }
    if replaced.is_empty() {
        return Ok(());
    }
    let records = store.records().map_err(store_error)?;
    let chain = ChainView::new(&records);
    let commands: std::collections::BTreeSet<&str> = records
        .iter()
        .filter_map(|record| match &record.payload {
            Payload::Admission(admission) => Some(admission.command_id.as_str()),
            _ => None,
        })
        .collect();
    let mut revocations = Vec::new();
    for command_id in commands {
        let uses = chain.admission(command_id).is_some_and(|current| {
            current
                .payload
                .secret_grants
                .iter()
                .any(|grant| replaced.contains(&grant.slot.as_str()))
        });
        let context = crate::settings_file::resolve::Context {
            command: Some(command_id),
            ..Default::default()
        };
        let needs_approval = crate::settings_file::safety::in_force_bool(
            &records,
            REPLACING_NEEDS_APPROVAL,
            &context,
        ) == Some(true);
        if uses
            && needs_approval
            && let Some((_, revocation)) =
                crate::lifecycle::revocation_in_force(&records, command_id)
        {
            revocations.push(revocation);
        }
    }
    if revocations.is_empty() {
        return Ok(());
    }
    store
        .append_decision(revocations, &[], None, now)
        .map_err(store_error)?;
    crate::decisions::invalidate_after(shared, store, now);
    Ok(())
}

/// `decision.secret_set`: the keychain item, then the slot's row.
pub(crate) async fn set(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionSecretSetParams = parse_params(params)?;
    named_slot(&params.slot)?;
    checked_value(&params.value)?;
    let DecisionSecretSetParams {
        slot,
        value,
        presence: assertion,
    } = params;
    let value = SecretValue::new(value);
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    shared
        .with_store(move |store: &mut Store| {
            // Presence is checked before the keychain is written, so a refused assertion leaves
            // the item as it was; the row's transaction consumes the challenge.
            let required = crate::presence_settings::asked(
                store,
                overcoil_protocol::presence::PresenceDecision::Secrets,
            )?;
            let challenge = checked_presence(
                &owner,
                store,
                required,
                assertion.as_ref(),
                &presence::secret_fingerprint(SET_MEMBER, &slot),
                now,
            )?;
            revoke_for_replacement(&owner, store, &[slot.as_str()], now)?;
            let set = store
                .set_secret(&slot, &value, challenge.as_deref(), now)
                .map_err(|error| match error {
                    SecretError::Keychain(error) => keychain_refused(&slot, &error),
                    SecretError::Store(error) => store_error(error),
                })?;
            to_map(&DecisionSecretSetResult {
                slot: set.row.slot,
                replaced: set.replaced,
                created_at: to_time(set.row.created_at),
                rotated_at: to_time(set.row.rotated_at),
            })
        })
        .await
        .map_err(internal)?
}

/// `decision.secret_remove`: the slot's row, then the keychain item.
pub(crate) async fn remove(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionSecretRemoveParams = parse_params(params)?;
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    shared
        .with_store(move |store: &mut Store| {
            let records = store.records().map_err(store_error)?;
            listed(store, &params.slot)?;
            let required = crate::presence_settings::asked(
                store,
                overcoil_protocol::presence::PresenceDecision::Secrets,
            )?;
            let challenge = checked_presence(
                &owner,
                store,
                required,
                params.presence.as_ref(),
                &presence::secret_fingerprint(REMOVE_MEMBER, &params.slot),
                now,
            )?;
            let Some(removed) = store
                .remove_secret(&params.slot, challenge.as_deref(), now)
                .map_err(store_error)?
            else {
                return Err(not_listed(&params.slot));
            };
            if let Err(error) = removed.item {
                eprintln!(
                    "overcoil-runtime: the keychain item of the removed secret slot {} was left: {error}",
                    params.slot
                );
                owner
                    .log
                    .failed(crate::runtime_log::Failure::KeychainItemLeft);
            }
            to_map(&DecisionSecretRemoveResult {
                grants: grants_of(&records, &params.slot),
                slot: params.slot,
                removed_at: to_time(now),
            })
        })
        .await
        .map_err(internal)?
}

/// Refuses a slot name no command can reference, at `/params/slot`.
fn named_slot(slot: &str) -> Result<(), Box<ProtocolError>> {
    named_slot_at(slot, "/params/slot")
}

/// Refuses a slot name no command can reference, at `field`.
pub(crate) fn named_slot_at(slot: &str, field: &str) -> Result<(), Box<ProtocolError>> {
    if referenceable(slot) {
        Ok(())
    } else {
        Err(invalid(
            field,
            "A slot name starts with a lowercase letter, holds only lowercase letters, digits and underscores, and is at most 64 bytes.",
        ))
    }
}

/// Refuses a value a slot can't hold, at `/params/value`, never echoing it: 1 to
/// [`MAX_SECRET_BYTES`] bytes of UTF-8 with no NUL.
pub(crate) fn checked_value(value: &str) -> Result<(), Box<ProtocolError>> {
    if value.is_empty() || value.contains('\0') {
        return Err(invalid(
            "/params/value",
            "A secret\u{2019}s value is not empty and holds no NUL character.",
        ));
    }
    if value.len() > MAX_SECRET_BYTES {
        return Err(error::error(
            "too_large",
            "A secret\u{2019}s value is at most 16,384 bytes.",
            Some("/params/value"),
            json!({"limit": MAX_SECRET_BYTES, "unit": "bytes"}),
        ));
    }
    Ok(())
}

fn not_listed(slot: &str) -> Box<ProtocolError> {
    error::error(
        "not_found",
        format!("No secret slot is named {slot}."),
        Some("/params/slot"),
        json!({"resource": "secret_slot"}),
    )
}

/// Refuses a slot the store doesn't list.
fn listed(store: &Store, slot: &str) -> Result<(), Box<ProtocolError>> {
    match store.secret_slot(slot).map_err(store_error)? {
        Some(_) => Ok(()),
        None => Err(not_listed(slot)),
    }
}

/// `decision.challenge` for a secret decision, named by its member and slot: every check of
/// the decision but presence and its value's, then a challenge bound to the operation and the
/// slot alone (`spec/policy/presence.md`). The result carries no payload, since the decision
/// appends no record.
pub(crate) async fn challenge(
    shared: &Arc<Shared>,
    member: &'static str,
    slot: String,
    value: String,
    now: i64,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    named_slot(&slot)?;
    let fingerprint = presence::secret_fingerprint(member, &slot);
    shared
        .with_store(move |store: &mut Store| {
            if member == REMOVE_MEMBER {
                listed(store, &slot)?;
            }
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
                payload: None,
                readmissions: None,
                child_admissions: None,
                reacknowledgments: None,
                setting_changes: None,
            })
        })
        .await
        .map_err(internal)?
}

/// `secret.list`: the slots the store holds, by name, each with the approvals in force that
/// grant it. It reads no keychain item.
pub async fn secret_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: PageParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let paging = match Paging::read(caller, "secret.list", &json!({}), params.page.as_ref()) {
        Ok(paging) => paging,
        Err(e) => return answer(Err(e)),
    };
    let read = shared
        .with_store(|store| {
            let slots = store.secret_slots().map_err(|e| e.to_string())?;
            let records = store.records().map_err(|e| e.to_string())?;
            Ok::<_, String>((slots, records))
        })
        .await;
    let (slots, records) = match read {
        Ok(Ok(read)) => read,
        Ok(Err(e)) | Err(e) => return answer(Err(ops::internal(e))),
    };
    let catalogue = shared.catalogue();
    let items: Vec<SecretEntry> = slots
        .into_iter()
        .map(|row| SecretEntry {
            grants: grants_of(&records, &row.slot),
            referenced_by: references_of(&catalogue, &row.slot),
            created_at: to_time(row.created_at),
            // The slot's row keeps when its value was last set and nothing else of it.
            value_set_at: to_time(row.rotated_at),
            slot: row.slot,
        })
        .collect();
    answer(ops::to_map(&paging.take(items)))
}

/// The commands whose current, valid file names the slot in its `env`, by command ID and then
/// variable, whether or not an approval grants it. It reads the files' declarations, never a
/// keychain item.
pub fn references_of(catalogue: &Catalogue, slot: &str) -> Vec<SecretReferenceEntry> {
    let mut references: Vec<SecretReferenceEntry> = catalogue
        .entries
        .iter()
        .filter(|entry| entry.state == CatalogueState::Valid && entry.is_present())
        .filter_map(|entry| {
            let env = match (&entry.command, &entry.version_2) {
                (Some(command), _) => command.frontmatter.env.as_ref(),
                (None, Some(command)) => command.frontmatter.env.as_ref(),
                (None, None) => None,
            };
            Some((entry.id.clone()?, env?))
        })
        .flat_map(|(command_id, env)| {
            env.iter()
                .filter_map(|(variable, value)| match value {
                    EnvValue::Secret(reference) if reference.secret == slot => {
                        Some(SecretReferenceEntry {
                            command_id: command_id.clone(),
                            variable: variable.clone(),
                        })
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect();
    references.sort_by(|a, b| {
        (a.command_id.as_str(), a.variable.as_str()).cmp(&(b.command_id.as_str(), &b.variable))
    });
    references.dedup();
    references
}

/// What resolving a run's slots gives: each granted variable with its value, in variable order.
pub(crate) type Resolved = Vec<(String, SecretValue)>;

/// Resolves every slot a dispatched run's `env` names, in the order of the variables they fill,
/// through the store's non-interactive keychain lookup. The first slot that doesn't resolve is
/// the run's `secret_unavailable`, naming the slot and never a value.
pub(crate) async fn resolve(
    shared: &Arc<Shared>,
    slots: &[(String, String)],
) -> Result<Resolved, Box<ProtocolError>> {
    if slots.is_empty() {
        return Ok(Vec::new());
    }
    let mut ordered = slots.to_vec();
    ordered.sort();
    shared
        .with_store(move |store: &mut Store| {
            ordered
                .into_iter()
                .map(|(variable, slot)| match store.resolve_secret(&slot) {
                    Ok(value) => Ok((variable, value)),
                    Err(unresolved) => Err(error::error(
                        "secret_unavailable",
                        format!(
                            "The secret slot {slot} could not be resolved ({}); set it or unlock the keychain in the app.",
                            unresolved.reason()
                        ),
                        None,
                        json!({"reason": unresolved.reason(), "slot": slot}),
                    )),
                })
                .collect()
        })
        .await
        .map_err(ops::internal)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_name_is_one_a_command_can_reference() {
        for good in ["a", "service_token", "k8s_2", &"a".repeat(64)] {
            assert!(referenceable(good), "{good}");
        }
        for bad in [
            "",
            "Token",
            "1token",
            "_token",
            "tok-en",
            "tok en",
            &"a".repeat(65),
        ] {
            assert!(!referenceable(bad), "{bad}");
        }
    }
}
