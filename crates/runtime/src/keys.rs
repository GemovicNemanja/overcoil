//! Stream Deck keys (`spec/export/stream-deck.md`): `key.record`, which keeps each command a
//! key names so condition 4 of the no-approval rule reads it, and the `key_refusal` a command
//! entry carries, why a key can't be given the command.
//!
//! Recording decides nothing for the person: a record only ever makes a command need approval,
//! and a key's press is a run request that passes every gate.

use std::sync::Arc;

use serde_json::{Map, Value};

use overcoil_catalogue::Entry;
use overcoil_format::Button;
use overcoil_format::v2::Kind;
use overcoil_integrations::export::Declaration;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    CatalogueState, KeyRecordParams, KeyRecordResult, KeyRefusal, KeyRefusalReason,
};

use crate::ops::{Answer, Caller, answer, internal, parse_params, to_map};
use crate::server::Shared;

/// Why a key can't be given the entry's command, the first that applies: `unavailable` for an
/// entry that isn't present and valid, `service` for a service, `button` for a file that doesn't
/// list `stream_deck`, and `inputs` with every parameter that has no default, in declaration
/// order; none when a key can be given it. It decides nothing.
pub(crate) fn key_refusal(entry: &Entry) -> Option<KeyRefusal> {
    let refusal = |reason, parameters| Some(KeyRefusal { reason, parameters });
    if !entry.is_present() || entry.state != CatalogueState::Valid || entry.id.is_none() {
        return refusal(KeyRefusalReason::Unavailable, Vec::new());
    }
    if entry
        .version_2
        .as_deref()
        .is_some_and(|command| command.kind == Kind::Service)
    {
        return refusal(KeyRefusalReason::Service, Vec::new());
    }
    if !entry.buttons().contains(&Button::StreamDeck) {
        return refusal(KeyRefusalReason::Button, Vec::new());
    }
    let missing: Vec<String> = entry
        .params()
        .iter()
        .filter(|param| !param.has_default())
        .map(|param| param.declared_name().to_owned())
        .collect();
    if missing.is_empty() {
        None
    } else {
        refusal(KeyRefusalReason::Inputs, missing)
    }
}

/// `key.record`: keeps the command ID with the calling principal and the time, unless a record
/// already holds it, without looking it up, so the answer is the same for every well-formed ID.
/// Refused in integrity lockdown before it writes.
pub async fn key_record(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(record(shared, caller, params).await)
}

async fn record(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: KeyRecordParams = parse_params(params)?;
    if !overcoil_catalogue::is_command_id(&params.command_id) {
        return Err(crate::decisions::invalid(
            "/params/command_id",
            "A key names a command by its ID, a lowercase UUID.",
        ));
    }
    let integrity = shared
        .with_store(|store| store.integrity())
        .await
        .map_err(internal)?;
    crate::gates::integrity(integrity)?;
    let command_id = params.command_id;
    let principal_id = caller.principal.principal_id.clone();
    let at = shared.now_ms();
    shared
        .with_store(move |store| store.record_key(&command_id, &principal_id, at))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    to_map(&KeyRecordResult {})
}
