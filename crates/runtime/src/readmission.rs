//! Re-approving unchanged commands together after a re-trust (`spec/policy/chain.md`, unchanged
//! commands after a re-trust; `spec/policy/decisions.md`, re-approving unchanged commands
//! together).
//!
//! A command's prior approval is an offer, never a grant: it is judged from the records of the
//! replaced chain that verify on their own under the key in force, it exists only when every
//! record naming the command or one of its schedules does, and it never falls back to an earlier
//! record. Nothing the replaced chain holds authorizes a run; the person's new admission, made
//! while seeing every command it covers, is what does.
//!
//! [`prior_approval`] and [`check_step`] are rules over values the caller supplies, so the
//! conformance tests drive them with the manifests; [`offers`] gathers those values from the
//! store and the catalogue.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use overcoil_catalogue::{Catalogue, Entry};
use overcoil_format::Button;
use overcoil_protocol::decisions::{AdmissionDecision, RecoveryResolution};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{CatalogueState, PriorApproval, ProfileUse, RunPolicy, SecretGrant};
use overcoil_store::chain::{ChainRecord, StoreError};
use overcoil_store::invocation::Scope;
use overcoil_store::open::Store;
use overcoil_store::policy::{Policy, Target};
use overcoil_store::recovery::ReplacedRecord;
use overcoil_store::schedules::row_state;

use crate::chain::ChainView;
use crate::error;
use crate::profiles;

/// One present file the catalogue lists for the command's ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File<'a> {
    pub valid: bool,
    /// Whether the file is a flow, which is never offered (`spec/policy/chain.md`, rule 8).
    pub flow: bool,
    /// The name of the root the file is in.
    pub root: &'a str,
    pub path: &'a str,
    pub executable_digest: Option<&'a str>,
    pub schema_digest: Option<&'a str>,
}

/// Everything a command's prior approval is judged from.
pub struct Facts<'a> {
    pub command_id: &'a str,
    /// The resolution the current chain's record 1 names, or none when the current chain began
    /// with anything but a recovery.
    pub resolution: Option<RecoveryResolution>,
    /// Every stored record of the replaced chain, each with whether it verifies on its own.
    pub replaced: &'a [ReplacedRecord],
    /// The current chain's records.
    pub current: &'a [ChainRecord],
    /// The present files the catalogue lists for the command's ID.
    pub files: &'a [File<'a>],
    /// Whether the command's latest tombstone is unrestored.
    pub archived: bool,
    /// The revision a profile name resolves to now, or none for a name that resolves to nothing.
    pub profile_revision: &'a dyn Fn(&str) -> Option<u64>,
    /// Whether the status the runtime holds for the file's executable digest and current
    /// examples revision is `failed`.
    pub examples_failed: bool,
    /// The IDs of the command's schedules, in the order the store lists them.
    pub schedules: &'a [&'a str],
}

/// Whether a stored record names any of `ids`: a string anywhere in its value, or in its text
/// when the bytes are not JSON at all, so a record too damaged to read is taken to name them.
fn names(record: &ReplacedRecord, ids: &[&str]) -> bool {
    fn mentions(value: &Value, ids: &[&str]) -> bool {
        match value {
            Value::String(text) => ids.contains(&text.as_str()),
            Value::Array(items) => items.iter().any(|item| mentions(item, ids)),
            Value::Object(members) => members
                .iter()
                .any(|(key, value)| ids.contains(&key.as_str()) || mentions(value, ids)),
            Value::Null | Value::Bool(_) | Value::Number(_) => false,
        }
    }
    match serde_json::from_str::<Value>(&record.json) {
        Ok(value) => mentions(&value, ids),
        Err(_) => ids.iter().any(|id| record.json.contains(id)),
    }
}

const fn run_policy(policy: Policy) -> RunPolicy {
    match policy {
        Policy::Confirm => RunPolicy::Confirm,
        Policy::AllowScoped => RunPolicy::AllowScoped,
        Policy::ConfirmTarget => RunPolicy::ConfirmTarget,
    }
}

fn object<T: serde::Serialize>(value: &T) -> Option<Map<String, Value>> {
    match serde_json::to_value(value) {
        Ok(Value::Object(object)) => Some(object),
        _ => None,
    }
}

/// The command's prior approval, or none unless every rule of `spec/policy/chain.md` (unchanged
/// commands after a re-trust) holds.
pub fn prior_approval(facts: &Facts<'_>) -> Option<PriorApproval> {
    let id = facts.command_id;
    // 1. The current chain began with a re-trust.
    if facts.resolution != Some(RecoveryResolution::Retrust) {
        return None;
    }
    // 2. Every record of the replaced chain naming the command or one of its schedules counts.
    let mut ids = vec![id];
    ids.extend(facts.schedules.iter().copied());
    if facts
        .replaced
        .iter()
        .any(|record| record.verified.is_none() && names(record, &ids))
    {
        return None;
    }
    let verified: Vec<ChainRecord> = facts
        .replaced
        .iter()
        .filter_map(|record| record.verified.clone())
        .collect();
    let replaced = ChainView::new(&verified);
    // 3. Its approval was in force at the end of that chain; a later run policy for the
    // generation decides the policy offered.
    let admission = replaced.admission(id)?;
    let generation = admission.payload.generation;
    if replaced.admission_revoked(id, generation) {
        return None;
    }
    let recorded_at = admission.recorded_at;
    let admission = admission.payload;
    let (policy, target, scope): (Policy, Option<Target>, Option<Scope>) =
        match replaced.run_policy(id, generation) {
            Some(record) => (
                record.payload.policy,
                record.payload.target,
                record.payload.scope,
            ),
            None => (
                admission.policy,
                admission.target.clone(),
                admission.scope.clone(),
            ),
        };
    // 4. Nothing has been decided about it since.
    let current = ChainView::new(facts.current);
    if current.admission(id).is_some() {
        return None;
    }
    // 5. The file is the one that approval named, in a root still registered.
    let [file] = facts.files else {
        return None;
    };
    if !file.valid
        || facts.archived
        || file.executable_digest != Some(admission.executable_digest.as_str())
        || file.schema_digest != Some(admission.schema_digest.as_str())
        || file.root != admission.source.root
        || file.path != admission.source.path
        || current.root(&admission.root).is_none()
    {
        return None;
    }
    // 6. Its profiles are unchanged.
    if admission
        .profiles
        .iter()
        .any(|profile| (facts.profile_revision)(&profile.name) != Some(profile.revision))
    {
        return None;
    }
    // 7. Its examples didn't last fail.
    if facts.examples_failed {
        return None;
    }
    // 8. It isn't a flow: a flow's admission pins generations of the replaced chain.
    if file.flow {
        return None;
    }
    Some(PriorApproval {
        generation,
        recorded_at,
        policy: run_policy(policy),
        target: match &target {
            Some(target) => Some(object(target)?),
            None => None,
        },
        scope: match &scope {
            Some(scope) => Some(object(scope)?),
            None => None,
        },
        profiles: admission
            .profiles
            .iter()
            .map(|profile| ProfileUse {
                name: profile.name.clone(),
                revision: profile.revision,
            })
            .collect(),
        secret_grants: admission
            .secret_grants
            .iter()
            .map(|grant| SecretGrant {
                slot: grant.slot.clone(),
                variable: grant.variable.clone(),
            })
            .collect(),
        // A command's schedules are its file's, so the re-approval turns them on as any approval
        // of a version does, and it names none to reconnect (`spec/policy/chain.md`).
    })
}

/// The pointer a step's command is reported under: `decision`, or its entry in `readmit`.
pub fn field(index: usize) -> String {
    match index.checked_sub(1) {
        None => "/params/decision".to_owned(),
        Some(entry) => format!("/params/readmit/{entry}"),
    }
}

pub(crate) fn refused(command_id: &str, reason: &str) -> Box<ProtocolError> {
    let message = match reason {
        "no_prior_approval" => {
            "The command has no approval from before the lockdown to repeat; review it on its own."
        }
        _ => {
            "The command\u{2019}s approval differs from the one before the lockdown; review it on its own."
        }
    };
    error::error(
        "readmission_refused",
        message,
        None,
        json!({"command_id": command_id, "reason": reason}),
    )
}

/// Whether a decision repeats its prior approval and nothing else: the same policy, target,
/// scope, profiles and secret grants, the lists in the same order, and no examples override.
pub fn repeats(decision: &AdmissionDecision, prior: &PriorApproval) -> bool {
    let listed = |items: &[Map<String, Value>]| {
        Value::Array(items.iter().cloned().map(Value::Object).collect())
    };
    decision.policy == prior.policy
        && decision.target == prior.target
        && decision.scope == prior.scope
        && serde_json::to_value(&prior.profiles).ok() == Some(listed(&decision.profiles))
        && serde_json::to_value(&prior.secret_grants).ok() == Some(listed(&decision.secret_grants))
        && !decision.examples_override
}

/// Checks a `decision.admit` step in the order `spec/policy/decisions.md` gives, up to presence:
/// no command twice, then each command in turn, `decision` first, through `ordinary` (every rule
/// of `decision.admit` but presence, given the command's pointer) and, when the step re-approves
/// several commands, its prior approval. A step of one command is the ordinary decision. The
/// first refusal refuses the whole step; otherwise what `ordinary` built for each command comes
/// back in order.
pub fn check_step<B>(
    step: &[&AdmissionDecision],
    mut ordinary: impl FnMut(&str, &AdmissionDecision) -> Result<B, Box<ProtocolError>>,
    prior: impl Fn(&str) -> Option<PriorApproval>,
) -> Result<Vec<B>, Box<ProtocolError>> {
    let readmitting = step.len() > 1;
    for (index, decision) in step.iter().enumerate() {
        if step[..index]
            .iter()
            .any(|earlier| earlier.command_id == decision.command_id)
        {
            return Err(error::error(
                "invalid_params",
                "A command is named once in a step.",
                Some(&field(index)),
                json!({}),
            ));
        }
    }
    let mut built = Vec::with_capacity(step.len());
    for (index, decision) in step.iter().enumerate() {
        built.push(ordinary(&field(index), decision)?);
        if readmitting {
            let Some(prior) = prior(&decision.command_id) else {
                return Err(refused(&decision.command_id, "no_prior_approval"));
            };
            if !repeats(decision, &prior) {
                return Err(refused(&decision.command_id, "differs_from_prior_approval"));
            }
        }
    }
    Ok(built)
}

/// The buttons each named command's approval in the replaced chain recorded, for a command that
/// has one: a re-approval repeats it only while the file lists no other
/// (`spec/policy/decisions.md`, `decision.admit`, the buttons).
/// An approval the move of the Raycast exports carries over records `raycast` here as at the
/// gates.
pub(crate) fn recorded_buttons(
    store: &Store,
    command_ids: &[String],
) -> Result<BTreeMap<String, Vec<Button>>, StoreError> {
    let Some(replaced) = store.replaced_chain()? else {
        return Ok(BTreeMap::new());
    };
    let verified: Vec<ChainRecord> = replaced
        .records
        .iter()
        .filter_map(|record| record.verified.clone())
        .collect();
    let view = ChainView::new(&verified);
    Ok(command_ids
        .iter()
        .filter_map(|id| {
            view.admission(id)
                .map(|admission| (id.clone(), view.recorded_buttons(&admission)))
        })
        .collect())
}

/// The safety key that decides whether unchanged commands are offered for approval together
/// after a re-trust.
pub const OFFER_UNCHANGED_AFTER_RECOVERY: &str = "approval.offer_unchanged_after_recovery";

/// The prior approval of each command named, read from the store and the catalogue now. A
/// command without one is left out, and every command is while
/// `approval.offer_unchanged_after_recovery` is false in force on the current chain, so each is
/// approved again on its own. `examples_failed` answers whether the status the runtime holds for
/// an entry's digest and current examples revision is `failed`, which counts against an offer
/// only while approving over failing examples needs an override for the command
/// ([`crate::decisions::override_needed`]).
pub(crate) fn offers(
    store: &Store,
    catalogue: &Catalogue,
    command_ids: &[String],
    examples_failed: &dyn Fn(&Entry) -> Result<bool, StoreError>,
) -> Result<BTreeMap<String, PriorApproval>, StoreError> {
    let mut found = BTreeMap::new();
    let Some(replaced) = store.replaced_chain()? else {
        return Ok(found);
    };
    if replaced.resolution != RecoveryResolution::Retrust {
        return Ok(found);
    }
    let current = store.records()?;
    let offered = crate::settings_file::safety::in_force_bool(
        &current,
        OFFER_UNCHANGED_AFTER_RECOVERY,
        &crate::settings_file::resolve::Context::default(),
    )
    .unwrap_or(false);
    if !offered {
        return Ok(found);
    }
    let current_view = ChainView::new(&current);
    let rows = store.profiles()?;
    let archived = store.archived_commands()?;
    let schedules = store.schedules()?;
    let profile_revision = |name: &str| {
        profiles::resolve(name, &rows, &current_view)
            .ok()
            .flatten()
            .map(|resolved| resolved.revision)
    };
    for id in command_ids {
        let present: Vec<&Entry> = catalogue
            .by_id(id)
            .into_iter()
            .filter(|entry| entry.is_present())
            .collect();
        let files: Vec<File<'_>> = present
            .iter()
            .map(|entry| File {
                valid: entry.state == CatalogueState::Valid,
                flow: entry.flow().is_some(),
                root: &entry.root.name,
                path: &entry.path,
                executable_digest: entry.executable_digest.as_deref(),
                schema_digest: entry.schema_digest.as_deref(),
            })
            .collect();
        let own: Vec<&str> = schedules
            .iter()
            .filter(|row| row.command_id == *id && row.state != row_state::REMOVED)
            .map(|row| row.schedule_id.as_str())
            .collect();
        let examples = match present.as_slice() {
            [entry] => crate::decisions::override_needed(&current, id) && examples_failed(entry)?,
            _ => false,
        };
        let facts = Facts {
            command_id: id,
            resolution: Some(replaced.resolution),
            replaced: &replaced.records,
            current: &current,
            files: &files,
            archived: archived.contains(id),
            profile_revision: &profile_revision,
            examples_failed: examples,
            schedules: &own,
        };
        if let Some(prior) = prior_approval(&facts) {
            found.insert(id.clone(), prior);
        }
    }
    Ok(found)
}
