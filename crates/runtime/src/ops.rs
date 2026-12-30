//! The operations an authenticated session may call: `runtime.status`, `command.list`,
//! `command.show`, `command.source`, `command.revisions`, `root.list`, `run.preview`,
//! `run.request`, `run.status`, `run.output` and `run.cancel` (`spec/protocol/operations.md`).
//! `result.get` is in `results`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io;
use std::sync::{Arc, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use overcoil_catalogue::{Availability, Catalogue, Entry, Resolution, ResolveError};
use overcoil_engine::bind::{self, Bound, Value as InputValue};
use overcoil_engine::environment::{Granted, Grants, INVOCATION_LIMIT};
use overcoil_engine::locations::Protection;
use overcoil_engine::{paths, preview};
use overcoil_format::v2;
use overcoil_protocol::decisions::RetentionChoice;
use overcoil_protocol::envelope::Request;
use overcoil_protocol::envelope::{Chunk, Diagnostic, Encoding, ProtocolError, Stream};
use overcoil_protocol::ops::{
    Advisory, AdvisoryKind, Approval, ApprovalFlow, ApprovalScope, ApprovalTarget,
    ApprovedStepGrant, ArgvItem, AuthoredCommand, AuthoredEnv, AuthoredSummary,
    BoundInputs as ProtocolInputs, BoundValue as ProtocolValue, CancelOutcome, Cancellation,
    Capability, ChangedSinceReview, CommandBasis, CommandCore, CommandEntry, CommandListParams,
    CommandParams, CommandRevisionsParams, CommandRunner, CommandShowResult, CommandSourceParams,
    CommandSourceResult, CommandSummary, CurrentRevision, Eligibility, EnvKind, EnvSource,
    ExamplesBasis, ExamplesStatus, GateResult, GateStatus, ITEM_INDEX_MAX, ITEMS_PATH_MAX,
    InputValue as WireValue, InvocationParams, LastRun, Listing, LockdownStatus, Masked,
    MixedScope, NotificationsRead, OperationName, Page, PageParams, PreviewAuthored,
    PreviewCommand, PreviewConfirmation, Principal, PriorApproval, ProcessOutcome, ProfileUse,
    RequestedBy, RequesterKind, Resolved, ResolvedEnv, ResultFileState, ReviewState, RevisionEntry,
    RevisionOrigin, RootEntry, RootState, RoutineState, Run, RunAccess, RunCancelParams,
    RunCancelResult, RunCounts, RunFlow, RunOutputParams, RunOutputResult, RunParams, RunPolicy,
    RunPreviewResult, RunRequestResult, RunState, RunStatusResult, RuntimeState,
    RuntimeStatusParams, RuntimeStatusResult, ScriptReview, SecretGrant, Source, StreamCapture,
    TaskOutcome, TaskStatus, Unresolved, UnresolvedFact,
};
use overcoil_store::artifacts::RoutineStateRow;
use overcoil_store::catalogue::RevisionOrigin as StoredOrigin;
use overcoil_store::chain::ChainRecord;
use overcoil_store::instant::to_time;
use overcoil_store::invocation::{
    BoundValue as StoredValue, ConfirmationPolicy, EnvSource as StoredEnvSource,
    PreparedInvocation, Scope as StoredScope,
};
use overcoil_store::policy::{ExamplesStatus as StoredExamplesStatus, Policy, Target};
use overcoil_store::reviews::ReviewNote;
use overcoil_store::runs::{
    self as runs, NewConfirmation, NewRun, Request as StoreRequest, RequestDecision,
    RequestOutcome, RunRow, RunsOf,
};

use crate::base64;
use crate::catalogue;
use crate::chain::ChainView;
use crate::confirmations;
use crate::digests;
use crate::error;
use crate::gates::{self, Facts, ForecastStatus, bind_error};
use crate::ids;
use crate::negotiation::RUNTIME_VERSIONS;
use crate::notifications::NotificationState;
use crate::observation::{self, Reach};
use crate::profiles;
use crate::review_bound;
use crate::run_facts::{self, RecordFacts};
use crate::server::Shared;
use crate::spans;
use crate::unapproved::{Read, WithoutApproval};
use overcoil_protocol::ops::Notifications;

/// A confirmation lasts 5 minutes (`spec/policy/dispatch.md`).
pub const CONFIRMATION_LIFETIME_MS: i64 = 300_000;

/// The most decoded bytes one `run.output` response carries.
pub const OUTPUT_RESPONSE_BYTES: u64 = 1024 * 1024;

/// The authenticated principal a request acts as.
#[derive(Debug, Clone)]
pub struct Caller {
    pub principal: Principal,
}

impl Caller {
    pub fn has(&self, capability: Capability) -> bool {
        self.principal.capabilities.contains(&capability)
    }

    /// Whether the caller is a button client, which reaches only its button's commands
    /// (`spec/protocol/principals.md`, capabilities).
    pub(crate) fn is_on_button(&self) -> bool {
        gates::button_of(self.principal.kind).is_some()
    }

    /// Whether the caller sees this entry: every caller but a button client sees every entry, and
    /// a button client only one whose current, valid file lists its button.
    pub(crate) fn sees(&self, entry: &Entry) -> bool {
        gates::button_of(self.principal.kind).is_none_or(|button| entry.buttons().contains(&button))
    }

    /// Whether the caller is the app, which only the approval endpoint's peer check makes it.
    pub(crate) fn is_app(&self) -> bool {
        self.principal.principal_id == crate::session::APP_PRINCIPAL_ID
            && self.principal.kind == overcoil_protocol::ops::ClientKind::App
    }

    /// How the caller reaches a run, or none for one it can't read (`crate::observation`).
    pub(crate) fn reach(&self, run: &RunRow) -> Option<Reach> {
        observation::reach(
            &self.principal.capabilities,
            self.requested(run),
            run.requested_by == "schedule",
        )
    }

    /// Whether the caller requested the run.
    pub(crate) fn requested(&self, run: &RunRow) -> bool {
        run.requester() == Some(&self.principal.principal_id)
    }
}

/// What an operation answers: a result or an error, with the deduplication members for a
/// deduplicated operation.
pub struct Answer {
    pub result: Result<Map<String, Value>, Box<ProtocolError>>,
    pub request_id: Option<String>,
    pub deduplicated: Option<bool>,
}

pub(crate) fn answer(result: Result<Map<String, Value>, Box<ProtocolError>>) -> Answer {
    Answer {
        result,
        request_id: None,
        deduplicated: None,
    }
}

pub(crate) fn to_map<T: serde::Serialize>(
    value: &T,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(error::error(
            "internal_error",
            "The result could not be serialized.",
            None,
            json!({"incident": "serialize"}),
        )),
    }
}

/// Parses an operation's parameters; a failure is `invalid_params` naming the member. An
/// unknown member is named where it is, and a missing one where it belongs, however deep
/// (`spec/protocol/errors.md`).
pub fn parse_params<T: DeserializeOwned>(
    params: &Map<String, Value>,
) -> Result<T, Box<ProtocolError>> {
    serde_json::from_value(Value::Object(params.clone())).map_err(|e| {
        let text = e.to_string();
        let field = if let Some(rest) = text.strip_prefix("unknown field `") {
            let mut quoted = rest.split('`').step_by(2);
            let member = quoted.next().unwrap_or_default();
            let expected: Vec<&str> = quoted.collect();
            unknown_member_at(params, member, &expected)
                .unwrap_or_else(|| format!("/params/{}", pointer_token(member)))
        } else if let Some(rest) = text.strip_prefix("missing field `") {
            let member = rest.split('`').next().unwrap_or_default();
            missing_member_at::<T>(params, member, &text)
                .unwrap_or_else(|| format!("/params/{}", pointer_token(member)))
        } else {
            "/params".to_owned()
        };
        error::error(
            "invalid_params",
            "The parameters don\u{2019}t match the operation.",
            Some(&field),
            json!({}),
        )
    })
}

/// Where an unknown member is in the parameters: the pointer of `member` in the first object, in
/// the order serde reads them, that holds it and otherwise only members of `expected`, the ones
/// the type that refused it reads; failing that, the first object that holds it at all. None
/// when no object holds it.
fn unknown_member_at(
    params: &Map<String, Value>,
    member: &str,
    expected: &[&str],
) -> Option<String> {
    let mut holders: Vec<(String, bool)> = Vec::new();
    holding(params, "/params", member, expected, &mut holders);
    holders
        .iter()
        .find(|(_, known_beside)| *known_beside)
        .or_else(|| holders.first())
        .map(|(at, _)| format!("{at}/{}", pointer_token(member)))
}

/// Collects, depth first, each object under `at` that holds `member`, and whether every other
/// member it holds is one of `expected`.
fn holding(
    object: &Map<String, Value>,
    at: &str,
    member: &str,
    expected: &[&str],
    holders: &mut Vec<(String, bool)>,
) {
    if object.contains_key(member) {
        let known_beside = object
            .keys()
            .all(|key| key == member || expected.contains(&key.as_str()));
        holders.push((at.to_owned(), known_beside));
    }
    for (key, value) in object {
        let below = format!("{at}/{}", pointer_token(key));
        match value {
            Value::Object(inner) => holding(inner, &below, member, expected, holders),
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    if let Value::Object(inner) = item {
                        holding(
                            inner,
                            &format!("{below}/{index}"),
                            member,
                            expected,
                            holders,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

/// How many objects that lack a missing member are tried before it is named at the top. Each try
/// reads the parameters again, so this keeps a large request's refusal cheap.
const MISSING_MEMBER_TRIES: usize = 64;

/// Values of every JSON kind, one of which any type that reads a member can take.
fn placeholders() -> [Value; 6] {
    [
        Value::Null,
        Value::Bool(false),
        json!(0),
        Value::String(String::new()),
        Value::Array(Vec::new()),
        Value::Object(Map::new()),
    ]
}

/// Where a missing member belongs: the pointer of `member` in the object that lacks it.
///
/// Serde names a missing member without the object that lacks it, so each object that lacks it
/// is tried in the order serde finishes reading them, inner before outer: it belongs in the first
/// one where giving it the member, with a value of any kind, ends `refusal`. An object whose type
/// doesn't read the member refuses it as unknown or ignores it, and a map, or a type that
/// defaults the member, takes one of the values without ending the refusal. None when no object
/// tried qualifies.
fn missing_member_at<T: DeserializeOwned>(
    params: &Map<String, Value>,
    member: &str,
    refusal: &str,
) -> Option<String> {
    let mut lacking = Vec::new();
    lacking_member(params, "", member, &mut lacking);
    let unknown = format!("unknown field `{member}`");
    let mut tried = Value::Object(params.clone());
    lacking
        .into_iter()
        .take(MISSING_MEMBER_TRIES)
        .find(|at| {
            placeholders().into_iter().all(|placeholder| {
                let Some(Value::Object(object)) = tried.pointer_mut(at) else {
                    return false;
                };
                // A new member is appended last, so removing it leaves the order as it was.
                object.insert(member.to_owned(), placeholder);
                let ended = match T::deserialize(&tried) {
                    Ok(_) => true,
                    Err(e) => {
                        let text = e.to_string();
                        text != refusal && !text.starts_with(&unknown)
                    }
                };
                if let Some(Value::Object(object)) = tried.pointer_mut(at) {
                    object.remove(member);
                }
                ended
            })
        })
        .map(|at| format!("/params{at}/{}", pointer_token(member)))
}

/// Collects the pointer, relative to the parameters, of each object under `at` that lacks
/// `member`, every object after the ones it holds.
fn lacking_member(object: &Map<String, Value>, at: &str, member: &str, lacking: &mut Vec<String>) {
    for (key, value) in object {
        let below = format!("{at}/{}", pointer_token(key));
        match value {
            Value::Object(inner) => lacking_member(inner, &below, member, lacking),
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    if let Value::Object(inner) = item {
                        lacking_member(inner, &format!("{below}/{index}"), member, lacking);
                    }
                }
            }
            _ => {}
        }
    }
    if !object.contains_key(member) {
        lacking.push(at.to_owned());
    }
}

/// A member name as one reference token of a JSON Pointer (RFC 6901).
fn pointer_token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

pub(crate) fn internal(detail: String) -> Box<ProtocolError> {
    error::error(
        "internal_error",
        "The runtime could not complete the operation.",
        None,
        json!({"incident": detail}),
    )
}

/// What a command's review state is read from: the chain, the rejection notes, the commands
/// whose latest tombstone is not restored, and the flows back to review because a pin their
/// approval records no longer holds.
pub(crate) type ReviewFacts = (
    Vec<ChainRecord>,
    Vec<ReviewNote>,
    Vec<String>,
    BTreeSet<String>,
);

pub(crate) async fn review_facts(shared: &Arc<Shared>) -> Result<ReviewFacts, Box<ProtocolError>> {
    let held = Arc::clone(shared);
    let (records, notes, archived, profiles, read) = shared
        .with_store(move |store| {
            let records = store.records()?;
            let notes = store.review_notes()?;
            let archived = store.archived_commands()?;
            let profiles = store.profiles()?;
            let read = Read::of(&held, store, &records)?;
            Ok::<_, overcoil_store::chain::StoreError>((records, notes, archived, profiles, read))
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let changed = pins_changed(shared, &records, &profiles, read.as_ref().map(Read::view));
    Ok((records, notes, archived, changed))
}

/// The flows of the served catalogue back to review because a pin their approval records no
/// longer holds (`spec/policy/flows.md`, child revisions), judged over `records`, the stored
/// `profiles` and `without_approval`, which says which changed children need no approval; with none
/// of it, every changed child sends its flows back.
pub(crate) fn pins_changed(
    shared: &Shared,
    records: &[ChainRecord],
    profiles: &[overcoil_store::profiles::ProfileRow],
    without_approval: Option<WithoutApproval<'_>>,
) -> BTreeSet<String> {
    with_world(shared, records, profiles, without_approval, |world| {
        world.flows_back_to_review()
    })
}

/// Whether one command of the served catalogue is a flow back to review because a pin its
/// approval records no longer holds, as [`pins_changed`] judges it.
pub(crate) fn pin_changed(
    shared: &Shared,
    records: &[ChainRecord],
    profiles: &[overcoil_store::profiles::ProfileRow],
    without_approval: Option<WithoutApproval<'_>>,
    command_id: &str,
) -> bool {
    with_world(shared, records, profiles, without_approval, |world| {
        world.back_to_review(command_id)
    })
}

/// Runs `read` over the served catalogue, its composition, `records` and the stored `profiles`.
fn with_world<T>(
    shared: &Shared,
    records: &[ChainRecord],
    profiles: &[overcoil_store::profiles::ProfileRow],
    without_approval: Option<WithoutApproval<'_>>,
    read: impl FnOnce(&crate::composite::facts::World<'_>) -> T,
) -> T {
    let catalogue = shared.catalogue();
    let composition = overcoil_catalogue::Composition::from_catalogue(&catalogue);
    let key = shared.commitment_key();
    read(&crate::composite::facts::World {
        catalogue: &catalogue,
        composition: &composition,
        records,
        profiles,
        key: &key,
        without_approval,
    })
}

/// The summary of a command as the catalogue holds it now, with the catalogue's title.
pub(crate) fn summary(entry: &Entry) -> CommandSummary {
    CommandSummary {
        id: entry.id.clone().unwrap_or_default(),
        root: entry.root.name.clone(),
        name: entry.name.clone().unwrap_or_default(),
        title: entry.title.clone(),
    }
}

pub(crate) fn candidates(entries: &[&Entry]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|e| json!({"id": e.id, "root": e.root.name, "name": e.name}))
            .collect(),
    )
}

/// Resolves a reference to an entry, with the entries that share its identity.
///
/// A button client reaches only the commands whose current, valid file lists its button, and
/// every other is to it one that doesn't exist (`spec/protocol/principals.md`, capabilities): it
/// is `command_not_found`, and it is never a candidate of an ambiguous reference.
pub(crate) fn resolve<'a>(
    caller: &Caller,
    catalogue: &'a Catalogue,
    reference: &str,
) -> Result<(&'a Entry, Vec<&'a Entry>), Box<ProtocolError>> {
    let ambiguous = |entries: &[&Entry]| {
        error::error(
            "ambiguous_command",
            format!("{reference} names commands in several roots."),
            Some("/params/command"),
            json!({"candidates": candidates(entries)}),
        )
    };
    let resolved = catalogue.resolve(reference);
    if !caller.is_on_button() {
        return match resolved {
            Ok(Resolution::One(entry)) => Ok((entry, vec![entry])),
            Ok(Resolution::Conflict(entries)) => Ok((entries[0], entries)),
            Err(ResolveError::NotFound) => Err(not_found(reference)),
            Err(ResolveError::Ambiguous(entries)) => Err(ambiguous(&entries)),
        };
    }
    match resolved {
        Ok(Resolution::One(entry)) if caller.sees(entry) => Ok((entry, vec![entry])),
        // Files in conflict over an identity aren't valid, so a button client sees none of them.
        Ok(_) | Err(ResolveError::NotFound) => Err(not_found(reference)),
        Err(ResolveError::Ambiguous(entries)) => {
            let seen: Vec<&Entry> = entries.into_iter().filter(|e| caller.sees(e)).collect();
            match seen.as_slice() {
                [] => Err(not_found(reference)),
                [entry] => Ok((entry, vec![entry])),
                _ => Err(ambiguous(&seen)),
            }
        }
    }
}

/// [`resolve`] for an operation that acts on a command's identity: a file without an ID, which a
/// path reference can name, is `command_not_found`, as for no match
/// (`spec/protocol/operations.md`, command references).
pub(crate) fn resolve_identified<'a>(
    caller: &Caller,
    catalogue: &'a Catalogue,
    reference: &str,
) -> Result<(&'a Entry, Vec<&'a Entry>), Box<ProtocolError>> {
    let found = resolve(caller, catalogue, reference)?;
    if found.0.id.is_none() {
        return Err(not_found(reference));
    }
    Ok(found)
}

fn not_found(reference: &str) -> Box<ProtocolError> {
    error::error(
        "command_not_found",
        format!("No command matches {reference}."),
        Some("/params/command"),
        json!({"reference": reference}),
    )
}

/// The review state, policy in force and disable flag the chain, the rejection notes and the
/// tombstones give an entry (`spec/protocol/operations.md`, review state). An entry with no file
/// present whose command's latest tombstone is not restored is `archived`; a note on the current
/// revision that no current admission covers is `rejected`; a flow in `pins_changed`, whose
/// approval records a pin that no longer holds, is not `approved`.
pub(crate) fn review(
    chain: &ChainView<'_>,
    notes: &[ReviewNote],
    archived: &[String],
    pins_changed: &BTreeSet<String>,
    entry: &Entry,
) -> (Option<ReviewState>, Option<RunPolicy>, bool) {
    let Some(id) = &entry.id else {
        return (None, None, false);
    };
    let disabled = chain.disabled(id);
    let policy_in_force = || {
        chain.admission(id).map(|admission| {
            match chain
                .run_policy(id, admission.payload.generation)
                .map_or(admission.payload.policy, |record| record.payload.policy)
            {
                Policy::Confirm => RunPolicy::Confirm,
                Policy::AllowScoped => RunPolicy::AllowScoped,
                Policy::ConfirmTarget => RunPolicy::ConfirmTarget,
            }
        })
    };
    if !entry.is_present() && archived.iter().any(|archived| archived == id) {
        return (Some(ReviewState::Archived), policy_in_force(), disabled);
    }
    let rejected = notes.iter().any(|note| {
        note.command_id == *id
            && Some(&note.full_file_revision) == entry.full_file_revision.as_ref()
    });
    let Some(admission) = chain.admission(id) else {
        let state = if rejected {
            ReviewState::Rejected
        } else {
            ReviewState::Proposed
        };
        return (Some(state), None, disabled);
    };
    let policy = policy_in_force();
    let current = !chain.admission_revoked(id, admission.payload.generation)
        && entry.executable_digest.as_deref() == Some(&admission.payload.executable_digest)
        && entry.schema_digest.as_deref() == Some(&admission.payload.schema_digest)
        && gates::records_buttons(chain, &admission, &entry.buttons())
        && !pins_changed.contains(id);
    let state = if current {
        ReviewState::Approved
    } else if rejected {
        ReviewState::Rejected
    } else {
        ReviewState::NeedsReview
    };
    (Some(state), policy, disabled)
}

pub(crate) fn run_state(state: &str) -> RunState {
    RunState::ALL
        .iter()
        .copied()
        .find(|s| s.as_str() == state)
        .unwrap_or(RunState::InterruptedUnknown)
}

/// The command's approval in force as the catalogue reports it (`spec/protocol/operations.md`,
/// approval and provenance): the current admission generation no revocation covers, with the
/// scope and target of its latest `run_policy` record or its own. An exact scope's commitments
/// become masks and a label target loses its text, so nothing a person must re-enter or keep
/// secret leaves here.
pub(crate) fn approval(chain: &ChainView<'_>, command_id: &str) -> Option<Approval> {
    let admission = chain.admission_in_force(command_id)?;
    let generation = admission.payload.generation;
    let (scope, target) = match chain.run_policy(command_id, generation) {
        Some(record) => (record.payload.scope, record.payload.target),
        None => (
            admission.payload.scope.clone(),
            admission.payload.target.clone(),
        ),
    };
    let admitted = admission.payload;
    Some(Approval {
        generation,
        recorded_at: admission.recorded_at,
        full_file_revision: admitted.full_file_revision,
        executable_digest: admitted.executable_digest,
        scope: scope.map(|scope| match scope {
            StoredScope::AnyValid => ApprovalScope::AnyValid,
            StoredScope::Exact { inputs } => ApprovalScope::Exact {
                inputs: masked_scope(inputs),
            },
        }),
        target: target.map(approval_target),
        secret_grants: admitted
            .secret_grants
            .into_iter()
            .map(|grant| SecretGrant {
                slot: grant.slot,
                variable: grant.variable,
            })
            .collect(),
        profiles: admitted
            .profiles
            .into_iter()
            .map(|profile| ProfileUse {
                name: profile.name,
                revision: profile.revision,
            })
            .collect(),
        examples: admitted.examples.map(|basis| ExamplesBasis {
            examples_revision: basis.examples_revision,
            status: match basis.status {
                StoredExamplesStatus::Passed => ExamplesStatus::Passed,
                StoredExamplesStatus::Failed => ExamplesStatus::Failed,
                StoredExamplesStatus::Unverified => ExamplesStatus::Unverified,
            },
            verification_id: basis.verification_id,
            overridden: basis.overridden,
        }),
        flow: admitted.flow.map(|flow| approval_flow(chain, *flow)),
    })
}

/// A scope's inputs as an approval reports them: each commitment a mask naming its parameter.
fn masked_scope(inputs: overcoil_store::invocation::BoundInputs) -> ProtocolInputs {
    inputs
        .into_iter()
        .map(|(name, value)| {
            let value = match value {
                StoredValue::Commitment(_) => ProtocolValue::Masked(Masked {
                    masked: true,
                    param: Some(name.clone()),
                }),
                StoredValue::Text(text) => ProtocolValue::Text(text),
                StoredValue::Integer(n) => ProtocolValue::Integer(n),
                StoredValue::Boolean(b) => ProtocolValue::Boolean(b),
            };
            (name, value)
        })
        .collect()
}

/// A target as an approval reports it: a label's kind without its text.
fn approval_target(target: Target) -> ApprovalTarget {
    match target {
        Target::Inputs { params } => ApprovalTarget::Inputs { params },
        Target::Label { .. } => ApprovalTarget::Label,
    }
}

/// What a flow's approval in force adds: each step grant, with whether it lies within its
/// child's policy in force now, false for a child with no approval in force; and the verdict the
/// admission recorded (`spec/protocol/operations.md`, approval and provenance).
fn approval_flow(
    chain: &ChainView<'_>,
    flow: overcoil_store::policy::FlowAdmission,
) -> ApprovalFlow {
    let verdict = match json!({
        "effective_risk": flow.effective_risk,
        "unattended": flow.unattended,
    }) {
        Value::Object(verdict) => verdict,
        _ => Map::new(),
    };
    let step_grants = flow
        .step_grants
        .into_iter()
        .map(|grant| {
            let lies_within = chain
                .admission_in_force(&grant.command_id)
                .is_some_and(|child| {
                    let generation = child.payload.generation;
                    let (policy, scope, target) =
                        match chain.run_policy(&grant.command_id, generation) {
                            Some(record) => (
                                record.payload.policy,
                                record.payload.scope,
                                record.payload.target,
                            ),
                            None => (
                                child.payload.policy,
                                child.payload.scope,
                                child.payload.target,
                            ),
                        };
                    gates::lies_within(&grant, &policy, scope.as_ref(), target.as_ref())
                });
            ApprovedStepGrant {
                policy: match grant.policy {
                    Policy::Confirm => RunPolicy::Confirm,
                    Policy::AllowScoped => RunPolicy::AllowScoped,
                    Policy::ConfirmTarget => RunPolicy::ConfirmTarget,
                },
                target: grant.target.map(approval_target),
                scope: grant.scope.map(|scope| MixedScope {
                    exact: masked_scope(scope.exact),
                    any_valid: scope.any_valid,
                }),
                step: grant.step,
                command_id: grant.command_id,
                lies_within,
            }
        })
        .collect();
    ApprovalFlow {
        step_grants,
        verdict,
    }
}

/// A revision's origin as the protocol names it.
fn origin(origin: StoredOrigin) -> RevisionOrigin {
    match origin {
        StoredOrigin::Managed => RevisionOrigin::ManagedWrite,
        StoredOrigin::Adoption => RevisionOrigin::Adoption,
        StoredOrigin::External => RevisionOrigin::ExternalEdit,
    }
}

/// What the store recorded of each entry's current revision, by command ID: how it came to be,
/// who wrote it and when Overcoil observed it. An entry without an ID has none.
async fn current_revisions(
    shared: &Arc<Shared>,
    entries: &[&Entry],
) -> Result<BTreeMap<String, CurrentRevision>, Box<ProtocolError>> {
    let wanted: Vec<(String, String)> = entries
        .iter()
        .filter_map(|entry| entry.id.clone().zip(entry.full_file_revision.clone()))
        .collect();
    shared
        .with_store(move |store| {
            let mut found = BTreeMap::new();
            for (id, revision) in wanted {
                if let Some(row) = store
                    .revisions(&id)?
                    .into_iter()
                    .find(|row| row.full_file_revision == revision)
                {
                    found.insert(
                        id,
                        CurrentRevision {
                            origin: origin(row.origin),
                            principal_id: row.written_by,
                            observed_at: to_time(row.first_observed_at),
                        },
                    );
                }
            }
            Ok::<_, overcoil_store::chain::StoreError>(found)
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))
}

/// What a catalogue entry carries beyond its file and the chain's review state: its last run,
/// its routine state and its current revision's provenance, each read from the store.
struct EntryFacts {
    last: BTreeMap<String, LastRun>,
    states: BTreeMap<String, RoutineStateRow>,
    revisions: BTreeMap<String, CurrentRevision>,
    /// Each command's own retention values, for the commands the store holds them for.
    retentions: BTreeMap<String, RetentionChoice>,
    /// The command-line tool a shim would call, which a shim's content names.
    cli: String,
    /// Each command's prior approval after a re-trust, for the app alone.
    priors: BTreeMap<String, PriorApproval>,
    /// When each archived command's latest tombstone was made.
    archived_at: BTreeMap<String, i64>,
    /// What `needs_approval` reads.
    approval: ApprovalFacts,
}

/// What a command's `needs_approval` and `eligibility` read besides the entry, as the gates do.
pub(crate) struct ApprovalFacts {
    /// None for a runtime that can't start a run without approval at all.
    read: Option<crate::unapproved::Read>,
    /// The chain's records, whose `setting_change` records give the approval keys in force.
    records: Vec<overcoil_store::chain::ChainRecord>,
    integrity: overcoil_store::chain::Integrity,
    catalogue: Arc<overcoil_catalogue::Catalogue>,
}

impl ApprovalFacts {
    /// Reads them from the store and the catalogue as they are now.
    pub(crate) async fn read(shared: &Arc<Shared>) -> Result<Self, Box<ProtocolError>> {
        let held = Arc::clone(shared);
        let (read, records, integrity) = shared
            .with_store(move |store| {
                let records = store.records()?;
                Ok((
                    crate::unapproved::Read::of(&held, store, &records)?,
                    records,
                    store.integrity(),
                ))
            })
            .await
            .map_err(internal)?
            .map_err(|e: overcoil_store::chain::StoreError| internal(e.to_string()))?;
        Ok(Self {
            read,
            records,
            integrity,
            catalogue: shared.catalogue(),
        })
    }

    /// The entry's `needs_approval` (`crate::unapproved::needs_approval`).
    pub(crate) fn needs_approval(&self, entry: &Entry) -> Option<bool> {
        let view = self.read.as_ref().map(crate::unapproved::Read::view);
        crate::unapproved::needs_approval(
            entry,
            &ChainView::new(&self.records),
            view.as_ref()
                .map(|view| (&view.unapproved, view.protection)),
        )
    }

    /// The entry's `eligibility` (`spec/protocol/operations.md`, approval and provenance): what a
    /// run of the version requested now would rest on, for a requester that is no client's, and
    /// what it would get. None for a file that isn't present and valid. It decides nothing.
    fn eligibility(
        &self,
        entry: &Entry,
        state: Option<ReviewState>,
        disabled: bool,
    ) -> Option<Eligibility> {
        let needs_approval = self.needs_approval(entry)?;
        let chain = ChainView::new(&self.records);
        let view = self.read.as_ref().map(crate::unapproved::Read::view);
        let command = process_command(entry);
        let fixes = command.as_ref().zip(view.as_ref()).map(|(command, view)| {
            crate::unapproved::fixed_by_file(
                command,
                entry
                    .version_2
                    .as_deref()
                    .and_then(|command| command.frontmatter.params.as_deref()),
                view.protection,
                view.unapproved.starter,
            )
        });
        let withdrawn = crate::unapproved::withdrawn(
            &chain,
            entry.id.as_deref().unwrap_or_default(),
            entry.executable_digest.as_deref(),
        );
        // A refusal no approval waiting for the person would lift.
        let refused = disabled
            || withdrawn
            || state == Some(ReviewState::Rejected)
            || self.integrity.lockdown().is_some()
            || chain.root(&entry.root.root_id).is_none();
        let basis = if refused {
            CommandBasis::Blocked
        } else if state == Some(ReviewState::Approved) {
            CommandBasis::Admitted
        } else if needs_approval {
            CommandBasis::Review
        } else {
            CommandBasis::Ordinary
        };
        let frontmatter = command.as_ref().map(|command| &command.frontmatter);
        let mut secrets: Vec<String> = frontmatter
            .and_then(|frontmatter| frontmatter.env.as_ref())
            .into_iter()
            .flatten()
            .filter_map(|(_, value)| match value {
                overcoil_format::EnvValue::Secret(reference) => Some(reference.secret.clone()),
                overcoil_format::EnvValue::Literal(_) => None,
            })
            .collect();
        secrets.sort();
        secrets.dedup();
        Some(Eligibility {
            basis,
            script_review: ScriptReview::Off,
            signer: None,
            access: RunAccess {
                // An approved run starts under Overcoil's responsibility whatever its file names.
                full_disk_access: command.is_some()
                    && (basis == CommandBasis::Admitted
                        || needs_approval
                        || fixes.is_some_and(|fixes| !fixes.overcoil.is_empty())),
                secrets,
                profiles: frontmatter
                    .and_then(|frontmatter| frontmatter.profiles.clone())
                    .unwrap_or_default(),
            },
        })
    }
}

/// A command that waits for the person's approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AwaitingApproval {
    pub command_id: String,
    /// Its title, or else its name.
    pub name: String,
    /// True for a version that changed since one was approved, false for one never approved.
    pub changed: bool,
}

/// The commands the app's decision window shows a page for, each waiting for its one tap: a
/// present, valid file that needs approval, whose version was never approved or changed since
/// (`spec/design/core-screens.md`, Command states), in the catalogue's order.
pub(crate) async fn awaiting_approval(
    shared: &Arc<Shared>,
) -> Result<Vec<AwaitingApproval>, Box<ProtocolError>> {
    let (records, notes, archived, pins_changed) = review_facts(shared).await?;
    let facts = ApprovalFacts::read(shared).await?;
    let chain = ChainView::new(&records);
    let mut awaiting = Vec::new();
    for entry in &facts.catalogue.entries {
        let Some(command_id) = &entry.id else {
            continue;
        };
        let changed = match review(&chain, &notes, &archived, &pins_changed, entry).0 {
            Some(ReviewState::Proposed) => false,
            Some(ReviewState::NeedsReview) => true,
            _ => continue,
        };
        if entry.state != overcoil_protocol::ops::CatalogueState::Valid
            || facts.needs_approval(entry) != Some(true)
            || awaiting
                .iter()
                .any(|seen: &AwaitingApproval| seen.command_id == *command_id)
        {
            continue;
        }
        awaiting.push(AwaitingApproval {
            command_id: command_id.clone(),
            name: entry
                .title
                .clone()
                .or_else(|| entry.name.clone())
                .unwrap_or_else(|| entry.path.clone()),
            changed,
        });
    }
    Ok(awaiting)
}

impl EntryFacts {
    async fn read(
        shared: &Arc<Shared>,
        caller: &Caller,
        entries: &[&Entry],
    ) -> Result<Self, Box<ProtocolError>> {
        let ids: Vec<String> = entries.iter().filter_map(|e| e.id.clone()).collect();
        let (retentions, archived_at) = shared
            .with_store(|store| {
                // In lockdown no command's own values are known, so none is reported.
                let retentions = match store.command_retentions() {
                    Err(overcoil_store::chain::StoreError::Lockdown(_)) => Default::default(),
                    other => other?,
                };
                Ok((retentions, store.archive_times()?))
            })
            .await
            .map_err(internal)?
            .map_err(|e: overcoil_store::chain::StoreError| internal(e.to_string()))?;
        let priors = prior_approvals(shared, caller, ids.clone()).await?;
        Ok(Self {
            approval: ApprovalFacts::read(shared).await?,
            last: last_runs(shared, caller, ids).await?,
            states: routine_states(shared).await?,
            revisions: current_revisions(shared, entries).await?,
            retentions,
            archived_at,
            cli: crate::exports::cli_path(shared),
            priors,
        })
    }
}

fn core(
    entry: &Entry,
    chain: &ChainView<'_>,
    notes: &[ReviewNote],
    archived: &[String],
    pins_changed: &BTreeSet<String>,
    facts: &EntryFacts,
) -> CommandCore {
    let (review_state, effective_policy, disabled) =
        review(chain, notes, archived, pins_changed, entry);
    let id = entry.id.as_deref();
    let states = &facts.states;
    let last_run = id.and_then(|id| facts.last.get(id).cloned());
    CommandCore {
        id: entry.id.clone(),
        root: entry.root.name.clone(),
        name: entry.name.clone(),
        source: Source {
            root: entry.root.name.clone(),
            path: entry.path.clone(),
        },
        catalogue_state: entry.state,
        review_state,
        disabled,
        allow_parallel_runs: entry
            .id
            .as_deref()
            .is_some_and(|id| chain.parallel_runs(id)),
        notify_when_finished: entry
            .id
            .as_deref()
            .is_some_and(|id| chain.notify_when_finished(id)),
        state: entry
            .id
            .as_ref()
            .and_then(|id| states.get(id))
            .map(|state| RoutineState {
                size_bytes: state.size_bytes,
                files: state.files,
                over_limit: state.over_limit,
                measured_at: to_time(state.measured_at),
            }),
        effective_policy,
        full_file_revision: entry.full_file_revision.clone(),
        executable_digest: entry.executable_digest.clone(),
        schema_digest: entry.schema_digest.clone(),
        last_run,
        approval: id.and_then(|id| approval(chain, id)),
        disabled_at: id.and_then(|id| chain.disabled_at(id)),
        archived_at: id
            .filter(|_| review_state == Some(ReviewState::Archived))
            .and_then(|id| facts.archived_at.get(id))
            .map(|at| to_time(*at)),
        buttons: entry.buttons(),
        current_revision: id.and_then(|id| facts.revisions.get(id).cloned()),
        raycast_refusal: crate::exports::exportable(entry, &facts.cli).err(),
        key_refusal: crate::keys::key_refusal(entry),
        needs_approval: facts.approval.needs_approval(entry),
        eligibility: facts.approval.eligibility(
            entry,
            review_state,
            disabled || entry_enabled(entry) == Some(false),
        ),
        retention: id.and_then(|id| facts.retentions.get(id).cloned()),
        prior_approval: id.and_then(|id| facts.priors.get(id).cloned()),
    }
}

/// The `enabled` member of an entry's file, none when it writes none.
fn entry_enabled(entry: &Entry) -> Option<bool> {
    entry
        .command
        .as_ref()
        .map(|command| command.frontmatter.enabled)
        .or_else(|| {
            entry
                .version_2
                .as_ref()
                .map(|command| command.frontmatter.enabled)
        })
        .flatten()
}

/// The prior approval of each command named, for the app alone: every other principal reads
/// none, since only the person can act on it (`spec/protocol/operations.md`, prior approval).
async fn prior_approvals(
    shared: &Arc<Shared>,
    caller: &Caller,
    ids: Vec<String>,
) -> Result<BTreeMap<String, PriorApproval>, Box<ProtocolError>> {
    if !caller.is_app() || ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let owner = Arc::clone(shared);
    shared
        .with_store(move |store| {
            let catalogue = owner.catalogue();
            let reach = owner.reach();
            crate::readmission::offers(store, &catalogue, &ids, &|entry| {
                crate::decisions::examples_failed(
                    store,
                    &catalogue,
                    entry,
                    catalogue::examples_revision(entry, &reach),
                )
            })
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))
}

/// Every command's last routine state measurement.
async fn routine_states(
    shared: &Arc<Shared>,
) -> Result<BTreeMap<String, RoutineStateRow>, Box<ProtocolError>> {
    shared
        .with_store(|store| store.routine_states())
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))
}

/// The store's selection of the runs a principal lists.
pub(crate) const fn runs_of(listed: observation::Listed, principal_id: &str) -> RunsOf<'_> {
    match listed {
        observation::Listed::All => RunsOf::All,
        observation::Listed::OwnAndScheduled => RunsOf::PrincipalAndScheduled(principal_id),
        observation::Listed::Own => RunsOf::Principal(principal_id),
    }
}

/// Each command's latest run the caller can observe, with its two outcomes as `run.status`
/// reports them.
async fn last_runs(
    shared: &Arc<Shared>,
    caller: &Caller,
    ids: Vec<String>,
) -> Result<BTreeMap<String, LastRun>, Box<ProtocolError>> {
    let listed = observation::listed(&caller.principal.capabilities);
    let principal = caller.principal.principal_id.clone();
    shared
        .with_store(move |store| {
            let of = runs_of(listed, &principal);
            let mut found = BTreeMap::new();
            for id in ids {
                if let Some(row) = store.last_run(&id, of)? {
                    // Flagged when the run's stored result flags findings.
                    let findings = store
                        .run_result(&row.run_id)?
                        .and_then(|stored| crate::results::stored(&stored).0)
                        .is_some_and(|result| result.flags_findings());
                    let last = LastRun {
                        state: run_state(&row.state),
                        ended_at: row.ended_at.map(to_time),
                        findings,
                        task_outcome: task_outcome(&row),
                        rejection_code: run_facts::rejection_code(&row),
                        run_id: row.run_id,
                    };
                    found.insert(id, last);
                }
            }
            Ok::<_, overcoil_store::chain::StoreError>(found)
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))
}

pub async fn runtime_status(shared: &Arc<Shared>, params: &Map<String, Value>) -> Answer {
    let params: RuntimeStatusParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    // The settings are read again unless the client asked for them as last read, as the app's
    // timer does while nothing shows them: the person changes them only in System Settings, and
    // every read leaves its lines in the system log (`spec/protocol/operations.md`).
    if params.notifications.unwrap_or_default() == NotificationsRead::Read {
        shared.refresh_notification_state().await;
    }
    // The grant is checked again once the latest check has stood the interval, before the
    // attention items are counted, so a grant the privacy daemon's notification never announced
    // still reaches the app, clearing its item as a run's check would (decision 0008).
    let full_disk_access = shared.access.recheck(crate::access::Recheck::STATUS);
    // Integrity is what the store last observed: the chain as verified at start and inside
    // every transaction that decided since, or the lockdown one of them found.
    let owner = Arc::clone(shared);
    let counts = shared
        .with_store(move |store| {
            let settled = owner.settings.settled();
            let (running, queued) = store.run_counts()?;
            // What the chain's safety values ask of presence now, so the app asks for Touch ID
            // as the runtime will check it.
            let presence = crate::presence_settings::InForce::read(store)?.settings();
            Ok::<_, overcoil_store::chain::StoreError>((
                running,
                store.serving_count()?,
                queued,
                install_missing_hosts(store),
                presence,
                approval_settings(store, settled),
            ))
        })
        .await
        .map_err(internal)
        .and_then(|counts| counts.map_err(|e| internal(e.to_string())));
    let (running, serving, queued, install, presence, approval) = match counts {
        Ok(counts) => counts,
        Err(e) => return answer(Err(e)),
    };
    let attention_items = match shared.attention_items().await {
        Ok(count) => count,
        Err(e) => return answer(Err(internal(e))),
    };
    // Kept in step with the store by the operation that just read it, so the integrity and the
    // lockdown member always agree.
    let lockdown = shared.lockdown();
    let result = RuntimeStatusResult {
        runtime_version: shared.product_version.clone(),
        protocol_versions: RUNTIME_VERSIONS.to_vec(),
        // A drained runtime is on its way to stopping, so it reports what it will do.
        state: if shared
            .shutting_down
            .load(std::sync::atomic::Ordering::SeqCst)
            || shared.is_draining()
        {
            RuntimeState::ShuttingDown
        } else if shared.is_starting() {
            RuntimeState::Starting
        } else {
            RuntimeState::Ready
        },
        started_at: to_time(shared.started_at),
        integrity: match lockdown {
            None => overcoil_protocol::ops::Integrity::Verified,
            Some(_) => overcoil_protocol::ops::Integrity::Lockdown,
        },
        lockdown: lockdown.map(|(lockdown, since)| LockdownStatus {
            cause: lockdown.cause,
            since: to_time(since),
        }),
        full_disk_access,
        notifications: match shared.notification_state() {
            NotificationState::Authorized => Notifications::Authorized,
            NotificationState::NotAsked => Notifications::NotAsked,
            NotificationState::Asking => Notifications::Asking,
            NotificationState::Refused => Notifications::Refused,
            NotificationState::Off => Notifications::Off,
            NotificationState::Unavailable => Notifications::Unavailable,
        },
        runs: RunCounts {
            running,
            serving,
            queued,
            running_limit: shared.limits.running(),
            queue_limit: shared.limits.queued(),
        },
        keep_awake: shared.keep_awake.status(),
        settings: {
            let mut settings = overcoil_protocol::ops::SettingsStatus {
                presence,
                approval,
                ..shared.settings.status()
            };
            settings.connections.install_missing_hosts = install;
            settings
        },
        attention_items,
    };
    answer(to_map(&result))
}

/// `connections.install_missing_hosts` in force on the chain, which the app reads before it
/// offers to install an agent host: false in lockdown and when the chain can't be read, so the
/// app never installs on a value nothing verified.
fn install_missing_hosts(store: &overcoil_store::open::Store) -> bool {
    if store.integrity().lockdown().is_some() {
        return false;
    }
    store.records().is_ok_and(|records| {
        crate::settings_file::safety::in_force_bool(
            &records,
            INSTALL_MISSING_HOSTS,
            &crate::settings_file::resolve::Context::default(),
        ) == Some(true)
    })
}

/// The approval settings in force, which decide what the app says of low-risk
/// commands: read as the gates read them ([`crate::unapproved::Needs`]), so the earlier rules
/// hold while the settings file isn't `settled`, and a chain that can't be read, or is in
/// lockdown, asks for everything.
fn approval_settings(
    store: &overcoil_store::open::Store,
    settled: bool,
) -> overcoil_protocol::ops::ApprovalSettings {
    let records = if store.integrity().lockdown().is_some() {
        None
    } else {
        store.records().ok()
    };
    let asks = |key: &str| {
        records.as_ref().is_none_or(|records| {
            crate::settings_file::safety::in_force_bool(
                records,
                key,
                &crate::settings_file::resolve::Context::default(),
            ) != Some(false)
        })
    };
    let always = asks(crate::unapproved::NEEDED_WHEN_ALWAYS);
    let access = !settled || asks(crate::unapproved::NEEDED_WHEN_ACCESS);
    let secret = !settled || asks(crate::unapproved::NEEDED_WHEN_SECRET);
    overcoil_protocol::ops::ApprovalSettings {
        always,
        access,
        secret,
        other: !settled
            || records
                .as_ref()
                .is_none_or(|records| other_work_needs_approval(records, always, access, secret)),
    }
}

/// Whether some low-risk work that `always`, `access` and `secret` in force everywhere don't
/// cover needs approval: by a value for one folder or client, or by another of the approval
/// settings.
fn other_work_needs_approval(
    records: &[overcoil_store::chain::ChainRecord],
    always: bool,
    access: bool,
    secret: bool,
) -> bool {
    use crate::settings_file::resolve::Target;
    use crate::unapproved::{
        NEEDED_WHEN, NEEDED_WHEN_ACCESS, NEEDED_WHEN_ALWAYS, NEEDED_WHEN_SECRET,
    };
    let catalogue = overcoil_protocol::settings::catalogue();
    let offered = catalogue.keys.iter().map(|key| key.key.as_str());
    let retired = catalogue.retired.iter().map(String::as_str);
    !always
        && offered
            .chain(retired)
            .filter(|key| key.starts_with(NEEDED_WHEN))
            .any(|key| {
                // Whether the values in force everywhere cover the key's work already, and whether
                // its own value there is one of the three reported by name.
                let (covered, reported) = match key {
                    NEEDED_WHEN_ALWAYS => (false, true),
                    NEEDED_WHEN_ACCESS => (access, true),
                    NEEDED_WHEN_SECRET => (access || secret, true),
                    _ => (false, false),
                };
                !covered
                    && crate::settings_file::safety::asked_at(records, key)
                        .iter()
                        .any(|target| !reported || *target != Target::Global)
            })
}

/// The safety key that lets Connect install a missing agent host (`spec/storage/settings.json`).
pub const INSTALL_MISSING_HOSTS: &str = "connections.install_missing_hosts";

/// One page of a listing: where it starts, how long it is, and the key that ties its cursors
/// to the operation, principal and non-page parameters that produced them
/// (`spec/protocol/envelopes.md`).
pub(crate) struct Paging {
    start: usize,
    limit: usize,
    key: String,
}

/// The refusal of a cursor this listing didn't give: another listing's, or one whose place the
/// listing can't read.
pub(crate) fn not_this_listings_cursor() -> Box<ProtocolError> {
    error::simple("invalid_cursor", "The cursor is not one this listing gave.")
}

/// The page request's limit, refused outside the schema's range, and the key that ties the
/// listing's cursors to its operation, principal and non-page parameters.
fn limit_and_key<P: Serialize>(
    caller: &Caller,
    op: &str,
    without_page: &P,
    page: Option<&Page>,
) -> Result<(usize, String), Box<ProtocolError>> {
    let limit = page
        .and_then(|page| page.limit)
        .unwrap_or(overcoil_protocol::ops::PAGE_LIMIT_DEFAULT);
    if !(1..=overcoil_protocol::ops::PAGE_LIMIT_MAX).contains(&limit) {
        return Err(error::error(
            "invalid_params",
            "The page limit is between 1 and 200.",
            Some("/params/page/limit"),
            json!({}),
        ));
    }
    let canonical = serde_json::to_value(without_page)
        .map(|v| v.to_string())
        .unwrap_or_default();
    let key = digests::sha256_hex(
        format!("{}\0{op}\0{canonical}", caller.principal.principal_id).as_bytes(),
    )[..16]
        .to_owned();
    Ok((usize::try_from(limit).unwrap_or(50), key))
}

impl Paging {
    /// Reads the page request, refusing a limit outside the schema's range and a cursor that
    /// another listing gave.
    pub(crate) fn read<P: Serialize>(
        caller: &Caller,
        op: &str,
        without_page: &P,
        page: Option<&Page>,
    ) -> Result<Self, Box<ProtocolError>> {
        let (limit, key) = limit_and_key(caller, op, without_page, page)?;
        let start = match page.and_then(|page| page.cursor.clone()).flatten() {
            None => 0,
            Some(cursor) => match cursor.split_once('.') {
                Some((index, digest)) if digest == key => {
                    index.parse().map_err(|_| not_this_listings_cursor())?
                }
                _ => return Err(not_this_listings_cursor()),
            },
        };
        Ok(Self { start, limit, key })
    }

    /// The page's items and the cursor for the next page, or none at the end.
    pub(crate) fn take<T>(&self, items: Vec<T>) -> Listing<T> {
        let total = items.len();
        let page: Vec<T> = items
            .into_iter()
            .skip(self.start)
            .take(self.limit)
            .collect();
        let end = self.start + page.len();
        Listing {
            items: page,
            next_cursor: (end < total).then(|| format!("{end}.{}", self.key)),
        }
    }
}

/// One page of a listing that resumes after the last item it gave rather than at a count, so an
/// item added before that place moves nothing after it: its limit, where it resumes, and the key
/// that ties its cursors to the listing (`spec/protocol/envelopes.md`). A cursor is the place,
/// which the listing reads, and the key; clients treat it as opaque.
pub(crate) struct KeyedPaging {
    pub(crate) limit: usize,
    /// Where the page resumes, as the listing wrote it; none from the first item.
    pub(crate) after: Option<String>,
    key: String,
}

impl KeyedPaging {
    /// Reads the page request, refusing a limit outside the schema's range and a cursor that
    /// another listing gave.
    pub(crate) fn read<P: Serialize>(
        caller: &Caller,
        op: &str,
        without_page: &P,
        page: Option<&Page>,
    ) -> Result<Self, Box<ProtocolError>> {
        let (limit, key) = limit_and_key(caller, op, without_page, page)?;
        let after = match page.and_then(|page| page.cursor.clone()).flatten() {
            None => None,
            Some(cursor) => match cursor.rsplit_once('.') {
                Some((place, digest)) if digest == key => Some(place.to_owned()),
                _ => return Err(not_this_listings_cursor()),
            },
        };
        Ok(Self { limit, after, key })
    }

    /// A page of `items` and the cursor that resumes at `next`, the place the listing wrote for
    /// the last of them, or none at the end.
    pub(crate) fn page<T>(&self, items: Vec<T>, next: Option<String>) -> Listing<T> {
        let next_cursor = next.map(|place| format!("{place}.{}", self.key));
        Listing { items, next_cursor }
    }
}

pub async fn command_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: CommandListParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let paging = match Paging::read(
        caller,
        "command.list",
        &CommandListParams {
            page: None,
            ..params.clone()
        },
        params.page.as_ref(),
    ) {
        Ok(paging) => paging,
        Err(e) => return answer(Err(e)),
    };
    let (records, notes, archived, pins_changed) = match review_facts(shared).await {
        Ok(facts) => facts,
        Err(e) => return answer(Err(e)),
    };
    let chain = ChainView::new(&records);
    let query = params.query.clone().flatten().map(|q| q.to_lowercase());
    let archived_listed = params.archived == Some(true)
        || params
            .review_states
            .as_ref()
            .is_some_and(|states| states.contains(&ReviewState::Archived));
    let catalogue = shared.catalogue();
    let matching: Vec<&Entry> = catalogue
        .entries
        .iter()
        .filter(|entry| {
            let (review_state, _, _) = review(&chain, &notes, &archived, &pins_changed, entry);
            caller.sees(entry)
                && (archived_listed || review_state != Some(ReviewState::Archived))
                && params
                    .root
                    .clone()
                    .flatten()
                    .is_none_or(|root| entry.root.name == root)
                && params
                    .catalogue_states
                    .as_ref()
                    .is_none_or(|states| states.contains(&entry.state))
                && params
                    .review_states
                    .as_ref()
                    .is_none_or(|states| review_state.is_some_and(|s| states.contains(&s)))
                && params
                    .tags
                    .as_ref()
                    .is_none_or(|tags| tags.iter().all(|tag| entry.tags.contains(tag)))
                && query.as_ref().is_none_or(|q| {
                    entry
                        .name
                        .as_ref()
                        .is_some_and(|name| name.to_lowercase().contains(q))
                        || entry
                            .title
                            .as_ref()
                            .is_some_and(|title| title.to_lowercase().contains(q))
                        || entry.tags.iter().any(|tag| tag.to_lowercase().contains(q))
                })
        })
        .collect();
    let page = paging.take(matching);
    let facts = match EntryFacts::read(shared, caller, &page.items).await {
        Ok(facts) => facts,
        Err(e) => return answer(Err(e)),
    };
    let items: Vec<CommandEntry> =
        page.items
            .iter()
            .map(|entry| CommandEntry {
                core: core(entry, &chain, &notes, &archived, &pins_changed, &facts),
                authored: entry.title.clone().zip(entry.risk).map(|(title, risk)| {
                    AuthoredSummary {
                        title,
                        risk: risk.into(),
                    }
                }),
            })
            .collect();
    answer(to_map(&Listing {
        items,
        next_cursor: page.next_cursor,
    }))
}

/// What the author wrote, as `command.show` reports it, for a valid file of either version. A
/// flow has no working directory, profiles, environment or exit codes, and its timeout is its
/// deadline (`spec/protocol/operations.md`, `command.show`).
fn authored(entry: &Entry) -> Option<AuthoredCommand> {
    if let Some(command) = entry.command.as_ref() {
        let fm = &command.frontmatter;
        return Some(AuthoredCommand {
            title: fm.title.clone(),
            description: fm.description.clone(),
            tags: fm.tags.clone().unwrap_or_default(),
            risk: fm.risk.into(),
            runner: command.run.runner.into(),
            cwd: Some(fm.cwd.clone()),
            params: entry.params(),
            profiles: fm.profiles.clone().unwrap_or_default(),
            env: authored_env(fm.env.clone()),
            timeout_seconds: u64::from(fm.timeout_seconds.unwrap_or(60)),
            success_exit_codes: exit_codes(fm.success_exit_codes.clone()),
        });
    }
    let command = entry.version_2.as_deref()?;
    let fm = &command.frontmatter;
    let (runner, success_exit_codes) = match &command.run {
        v2::Run::Flow(_) => (CommandRunner::Flow, Vec::new()),
        v2::Run::Process(block) => (
            block.runner.into(),
            exit_codes(fm.success_exit_codes.clone()),
        ),
    };
    Some(AuthoredCommand {
        title: fm.title.clone(),
        description: fm.description.clone(),
        tags: fm.tags.clone().unwrap_or_default(),
        risk: fm.risk.into(),
        runner,
        cwd: fm.cwd.clone(),
        params: entry.params(),
        profiles: fm.profiles.clone().unwrap_or_default(),
        env: authored_env(fm.env.clone()),
        timeout_seconds: u64::from(fm.timeout_seconds.unwrap_or(60)),
        success_exit_codes,
    })
}

/// The authored environment by name and kind, never a literal's value.
fn authored_env(env: Option<BTreeMap<String, overcoil_format::EnvValue>>) -> Vec<AuthoredEnv> {
    env.unwrap_or_default()
        .into_iter()
        .map(|(name, value)| match value {
            overcoil_format::EnvValue::Literal(_) => AuthoredEnv {
                name,
                kind: EnvKind::Literal,
                slot: None,
            },
            overcoil_format::EnvValue::Secret(reference) => AuthoredEnv {
                name,
                kind: EnvKind::Secret,
                slot: Some(reference.secret),
            },
        })
        .collect()
}

/// The exit codes a command accepts, `0` alone when it names none.
fn exit_codes(codes: Option<Vec<u8>>) -> Vec<i64> {
    codes
        .unwrap_or_else(|| vec![0])
        .into_iter()
        .map(i64::from)
        .collect()
}

pub async fn command_show(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: CommandParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let catalogue = shared.catalogue();
    let (entry, _) = match resolve(caller, &catalogue, &params.command) {
        Ok(found) => found,
        Err(e) => return answer(Err(e)),
    };
    let (records, notes, archived, pins_changed) = match review_facts(shared).await {
        Ok(facts) => facts,
        Err(e) => return answer(Err(e)),
    };
    let chain = ChainView::new(&records);
    let facts = match EntryFacts::read(shared, caller, &[entry]).await {
        Ok(facts) => facts,
        Err(e) => return answer(Err(e)),
    };
    // The last reviewed revision is the one the current admission names. A different
    // executable digest is a behavior change; the same digest under a different revision is a
    // change to prose or inert members alone.
    let admission = entry.id.as_ref().and_then(|id| chain.admission(id));
    let behavior = admission.as_ref().is_some_and(|admission| {
        entry.executable_digest.as_deref() != Some(&admission.payload.executable_digest)
    });
    let prose = !behavior
        && admission.as_ref().is_some_and(|admission| {
            entry.full_file_revision.as_deref() != Some(&admission.payload.full_file_revision)
        });
    let source = entry.source_name();
    let slots = match saved_slots(shared).await {
        Ok(slots) => slots,
        Err(e) => return answer(Err(e)),
    };
    let composition = catalogue::composition_diagnostics(entry, &catalogue);
    let Reviewed {
        diagnostics,
        diagnostics_omitted,
        advisories,
        advisories_omitted,
    } = match reviewed(entry, &composition, &slots, &source, None) {
        Ok(reviewed) => reviewed,
        Err(e) => return answer(Err(e)),
    };
    let result = CommandShowResult {
        core: core(entry, &chain, &notes, &archived, &pins_changed, &facts),
        authored: authored(entry),
        examples_revision: catalogue::examples_revision(entry, &shared.reach()),
        changed_since_review: ChangedSinceReview { behavior, prose },
        diagnostics,
        advisories,
        diagnostics_omitted,
        advisories_omitted,
    };
    answer(to_map(&result))
}

/// The names of the slots the store holds, which decide `secret_slot_missing`.
pub(crate) async fn saved_slots(
    shared: &Arc<Shared>,
) -> Result<BTreeSet<String>, Box<ProtocolError>> {
    shared
        .with_store(|store| store.secret_slots().map_err(|e| e.to_string()))
        .await
        .map_err(internal)?
        .map(|rows| rows.into_iter().map(|row| row.slot).collect())
        .map_err(internal)
}

/// What the review reports for one file, each span located in its source.
pub(crate) struct Reviewed {
    pub diagnostics: Vec<Diagnostic>,
    pub diagnostics_omitted: review_bound::Omitted,
    pub advisories: Vec<Advisory>,
    pub advisories_omitted: review_bound::Omitted,
}

/// The review of an entry: its `format` diagnostics, then `composition`, a flow's composition
/// diagnostics, then, for a valid file that runs a process, the findings `check` adds
/// (`spec/environment/checks.md`) and a `secret_slot_missing` for each slot its `env` names that
/// `slots` lacks; then the static advisories (`spec/format/advisories.md`). As many with each
/// code, and of each kind, as the review's bound carries, with how many it left out, each
/// advisory's subject cut to it. Spans are located in the entry's file, or, with `given`, in the
/// content a write was given, which the entry's file holds with an `id` inserted.
pub(crate) fn reviewed(
    entry: &Entry,
    composition: &[overcoil_format::Diagnostic],
    slots: &BTreeSet<String>,
    source: &str,
    given: Option<&[u8]>,
) -> Result<Reviewed, Box<ProtocolError>> {
    let in_given = |span: overcoil_format::ByteSpan| match given {
        Some(content) => overcoil_format::locate(content, &entry.bytes, span),
        None => span,
    };
    let span_of = |span: overcoil_format::ByteSpan| match given {
        Some(content) => spans::span(source, content, in_given(span)),
        None => spans::span(source, &entry.bytes, span),
    };
    let mut bound = review_bound::Bound::default();
    let mut diagnostics: Vec<Diagnostic> = entry
        .diagnostics
        .iter()
        .chain(composition)
        .filter(|d| bound.admit(d.code.as_str()))
        .map(|d| match given {
            Some(content) => spans::diagnostic(
                source,
                content,
                &overcoil_format::Diagnostic {
                    span: in_given(d.span),
                    ..d.clone()
                },
            ),
            None => spans::entry_diagnostic(source, entry, d),
        })
        .collect();
    let command = process_command(entry);
    if let Some(command) = &command {
        let mut found = overcoil_engine::findings::scan(&entry.bytes, command)
            .map_err(|error| internal(error.to_string()))?;
        found.extend(overcoil_engine::slots::missing(command, &|slot| {
            slots.contains(slot)
        }));
        diagnostics.extend(
            found
                .into_iter()
                .filter(|finding| bound.admit(&finding.code))
                .map(|finding| spans::located_finding(finding, span_of)),
        );
    }
    let diagnostics_omitted = bound.omitted();
    let Some(command) = command else {
        return Ok(Reviewed {
            diagnostics,
            diagnostics_omitted,
            advisories: Vec::new(),
            advisories_omitted: None,
        });
    };
    let found = overcoil_engine::advisories::analyze(&entry.bytes, &command)
        .map_err(|error| internal(error.to_string()))?;
    let mut bound = review_bound::Bound::default();
    let advisories = found
        .into_iter()
        .filter(|advisory| bound.admit(&advisory.kind))
        .map(|advisory| {
            let kind: AdvisoryKind = serde_json::from_value(Value::String(advisory.kind))
                .map_err(|error| internal(format!("advisory kind: {error}")))?;
            let (subject, subject_truncated) = match advisory.subject.map(review_bound::cut_subject)
            {
                Some((subject, truncated)) => (Some(subject), truncated),
                None => (None, false),
            };
            Ok(Advisory {
                kind,
                detail: advisory.detail,
                subject,
                subject_truncated,
                span: span_of(advisory.span),
            })
        })
        .collect::<Result<Vec<_>, Box<ProtocolError>>>()?;
    Ok(Reviewed {
        diagnostics,
        diagnostics_omitted,
        advisories,
        advisories_omitted: bound.omitted(),
    })
}

/// A valid entry's command that runs a process, as version 1 writes its members: a version 1
/// command, or a version 2 work command or service read the same way. None for a flow and for
/// any file that isn't valid.
pub(crate) fn process_command(entry: &Entry) -> Option<overcoil_format::Command> {
    match (&entry.command, &entry.version_2) {
        (Some(command), _) => Some(command.clone()),
        (None, Some(command)) => command.version_1(),
        (None, None) => None,
    }
}

/// `command_unavailable` for an entry whose file cannot be read now.
pub(crate) fn unavailable(
    catalogue: &Catalogue,
    entry: &Entry,
    message: &str,
) -> Box<ProtocolError> {
    error::error(
        "command_unavailable",
        message,
        None,
        json!({"reason": catalogue::unavailable_reason(catalogue, entry)}),
    )
}

/// `identity_conflict` naming every file that claims the identity.
pub(crate) fn identity_conflict(entries: &[&Entry]) -> Box<ProtocolError> {
    let sources: Vec<Value> = entries
        .iter()
        .map(|e| json!({"root": e.root.name, "path": e.path}))
        .collect();
    error::error(
        "identity_conflict",
        "More than one file claims this command\u{2019}s identity.",
        None,
        json!({"sources": sources}),
    )
}

/// A file's bytes as the protocol carries them: text when they are UTF-8, base64 otherwise.
pub(crate) fn encoded(bytes: Vec<u8>) -> (Encoding, String) {
    match String::from_utf8(bytes) {
        Ok(text) => (Encoding::Utf8, text),
        Err(error) => (Encoding::Base64, base64::encode_standard(error.as_bytes())),
    }
}

pub async fn command_source(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: CommandSourceParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let catalogue = shared.catalogue();
    let (entry, conflict) = match resolve(caller, &catalogue, &params.command) {
        Ok(found) => found,
        Err(e) => return answer(Err(e)),
    };
    if conflict.len() > 1 {
        return answer(Err(identity_conflict(&conflict)));
    }
    let command_id = entry.id.clone();
    let source = Source {
        root: entry.root.name.clone(),
        path: entry.path.clone(),
    };
    let (full_file_revision, bytes) = match params.revision.flatten() {
        // The current bytes are read again, so the answer is the file as it is now.
        None => {
            if !entry.is_present() {
                return answer(Err(unavailable(
                    &catalogue,
                    entry,
                    "The command file cannot be read now.",
                )));
            }
            if !shared.reach().may_read(&entry.absolute) {
                return answer(Err(error::error(
                    "command_unavailable",
                    "The command file is in a protected location Overcoil reads only with Full Disk Access.",
                    None,
                    json!({"reason": "full_disk_access"}),
                )));
            }
            match fs::read(&entry.absolute) {
                Ok(bytes) => (overcoil_format::full_file_revision(&bytes), bytes),
                Err(source) if source.kind() == io::ErrorKind::NotFound => {
                    return answer(Err(error::error(
                        "command_unavailable",
                        "The command file is no longer there.",
                        None,
                        json!({"reason": "missing"}),
                    )));
                }
                Err(_) => {
                    return answer(Err(error::error(
                        "command_unavailable",
                        "The command file cannot be read.",
                        None,
                        json!({"reason": "offline"}),
                    )));
                }
            }
        }
        Some(revision) => {
            // Revisions are kept per command ID, so a file without one has none but its
            // current bytes.
            let Some(lookup_id) = command_id.clone() else {
                return answer(Err(revision_not_found()));
            };
            let lookup_revision = revision.clone();
            let found = shared
                .with_store(move |store| store.revision_source(&lookup_id, &lookup_revision))
                .await
                .map_err(internal)
                .and_then(|found| found.map_err(|e| internal(e.to_string())));
            match found {
                Ok(Some(Some(bytes))) => (revision, bytes),
                Ok(Some(None)) => {
                    return answer(Err(error::error(
                        "payload_expired",
                        "Retention removed this revision\u{2019}s bytes.",
                        Some("/params/revision"),
                        json!({"payload": "source"}),
                    )));
                }
                Ok(None) => return answer(Err(revision_not_found())),
                Err(e) => return answer(Err(e)),
            }
        }
    };
    let size = bytes.len() as u64;
    let (encoding, content) = encoded(bytes);
    answer(to_map(&CommandSourceResult {
        command_id,
        source,
        full_file_revision,
        size,
        encoding,
        content,
    }))
}

fn revision_not_found() -> Box<ProtocolError> {
    error::error(
        "not_found",
        "Overcoil never observed that revision of the command.",
        Some("/params/revision"),
        json!({"resource": "revision"}),
    )
}

pub async fn command_revisions(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: CommandRevisionsParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let paging = match Paging::read(
        caller,
        "command.revisions",
        &CommandParams {
            command: params.command.clone(),
        },
        params.page.as_ref(),
    ) {
        Ok(paging) => paging,
        Err(e) => return answer(Err(e)),
    };
    let catalogue = shared.catalogue();
    let (entry, _) = match resolve(caller, &catalogue, &params.command) {
        Ok(found) => found,
        Err(e) => return answer(Err(e)),
    };
    let Some(command_id) = entry.id.clone() else {
        return answer(to_map(&paging.take(Vec::<RevisionEntry>::new())));
    };
    let lookup_id = command_id.clone();
    let read = shared
        .with_store(move |store| {
            let rows = store.revisions(&lookup_id)?;
            let sources = rows
                .iter()
                .map(|row| store.revision_source(&lookup_id, &row.full_file_revision))
                .collect::<Result<Vec<_>, _>>()?;
            let records = store.records()?;
            Ok::<_, overcoil_store::chain::StoreError>((rows, sources, records))
        })
        .await
        .map_err(internal)
        .and_then(|read| read.map_err(|e| internal(e.to_string())));
    let (rows, sources, records) = match read {
        Ok(read) => read,
        Err(e) => return answer(Err(e)),
    };
    let chain = ChainView::new(&records);
    let items: Vec<RevisionEntry> = rows
        .into_iter()
        .zip(sources)
        .map(|(row, source)| {
            let approved_at = chain.approved_at(&command_id, &row.full_file_revision);
            (row, source, approved_at)
        })
        .map(|(row, source, approved_at)| RevisionEntry {
            approved: approved_at.is_some(),
            approved_at,
            // The digest is computed from the retained bytes, by the canonical form of the
            // version the revision declares; an expired or invalid revision has none.
            executable_digest: source
                .flatten()
                .and_then(|bytes| overcoil_format::parse_document(&bytes).document)
                .map(|document| document.executable_digest()),
            full_file_revision: row.full_file_revision,
            observed_at: to_time(row.first_observed_at),
            origin: origin(row.origin),
            principal_id: row.written_by,
            source_retained: row.source_retained,
        })
        .collect();
    answer(to_map(&paging.take(items)))
}

pub async fn root_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: PageParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let paging = match Paging::read(caller, "root.list", &json!({}), params.page.as_ref()) {
        Ok(paging) => paging,
        Err(e) => return answer(Err(e)),
    };
    let catalogue = shared.catalogue();
    let mut items: Vec<RootEntry> = shared
        .roots()
        .iter()
        .map(|registered| RootEntry {
            root_id: registered.root.root_id.clone(),
            name: registered.root.name.clone(),
            path: registered.root.path.to_string_lossy().into_owned(),
            state: match catalogue
                .root(&registered.root.name)
                .map(|status| status.availability)
            {
                Some(Availability::Available) => RootState::Available,
                _ => RootState::Unavailable,
            },
            registered_at: registered.registered_at.clone(),
            writable: caller
                .principal
                .writable_roots
                .contains(&registered.root.root_id),
        })
        .collect();
    items.sort_by(|a, b| (&a.name, &a.root_id).cmp(&(&b.name, &b.root_id)));
    answer(to_map(&paging.take(items)))
}

/// The availability check `run.preview` and `run.request` make before they look at inputs: a
/// resolved command whose one entry has no file present, archived included, or whose root can't
/// be read is `command_unavailable` with the entry's reason. It has no declarations to bind
/// inputs against, so its inputs are never looked at. Several entries claiming the identity are
/// left to the valid-definition gate, which refuses them with `identity_conflict` first.
pub(crate) fn availability(
    catalogue: &Catalogue,
    entry: &Entry,
    conflict: &[&Entry],
) -> Result<(), Box<ProtocolError>> {
    if conflict.len() > 1 || entry.is_present() {
        return Ok(());
    }
    Err(unavailable(
        catalogue,
        entry,
        "The command file cannot be read now.",
    ))
}

/// A service, which runs only in a flow's scope, is refused wherever a run of it would be asked
/// for, and by `example.put`, since no verification runs one: `invalid_params` with reason
/// `service_only` at `/params/command`, before anything is recorded or written
/// (`spec/protocol/operations.md`, `run.request` and `example.put`).
pub(crate) fn refuse_service(entry: &Entry) -> Result<(), Box<ProtocolError>> {
    match entry.version_2.as_deref() {
        Some(command) if command.kind == v2::Kind::Service => {
            Err(crate::flows::request::service_only())
        }
        _ => Ok(()),
    }
}

/// The checks `run.preview` and `run.request` share after the availability check: the
/// expected schema digest, then the inputs bound against the declarations. A failure here
/// creates no record.
fn bind_inputs(entry: &Entry, params: &InvocationParams) -> Result<Bound, Box<ProtocolError>> {
    if let Some(expected) = &params.expected_schema_digest
        && entry.schema_digest.as_ref() != Some(expected)
    {
        return Err(error::error(
            "stale_schema",
            "The command\u{2019}s parameter declarations changed.",
            Some("/params/expected_schema_digest"),
            json!({"current_schema_digest": entry.schema_digest}),
        ));
    }
    let declarations = entry
        .command
        .as_ref()
        .and_then(|c| c.frontmatter.params.clone())
        .unwrap_or_default();
    let supplied: BTreeMap<String, InputValue> = params
        .inputs
        .iter()
        .map(|(name, value)| {
            let value = match value {
                WireValue::Text(text) => InputValue::Text(text.clone()),
                WireValue::Integer(n) => InputValue::Integer(*n),
                WireValue::Boolean(b) => InputValue::Boolean(*b),
                // No version 1 declaration accepts one, so binding refuses it with `type`.
                WireValue::Json(value) => InputValue::Json(value.clone()),
            };
            (name.clone(), value)
        })
        .collect();
    bind::bind(&declarations, &supplied).map_err(bind_error)
}

/// `run.request`'s checks after the availability check for a version 2 work command: the
/// expected schema digest, then the inputs bound against its declarations as version 2 binds
/// them, a `json` one as its value (`spec/protocol/operations.md`, `run.request`). A failure here
/// creates no record.
fn bind_work_inputs(
    entry: &Entry,
    command: &v2::Command,
    raw: &Map<String, Value>,
    params: &InvocationParams,
) -> Result<Bound, Box<ProtocolError>> {
    if let Some(expected) = &params.expected_schema_digest
        && entry.schema_digest.as_ref() != Some(expected)
    {
        return Err(error::error(
            "stale_schema",
            "The command\u{2019}s parameter declarations changed.",
            Some("/params/expected_schema_digest"),
            json!({"current_schema_digest": entry.schema_digest}),
        ));
    }
    let supplied: BTreeMap<String, Value> = raw
        .get("inputs")
        .and_then(Value::as_object)
        .map(|inputs| {
            inputs
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    let declarations = command.frontmatter.params.clone().unwrap_or_default();
    bind::bind_version_2(&declarations, &supplied)
        .map(|bound| crate::flows::inputs::as_bound(&bound))
        .map_err(bind_error)
}

/// The path inputs against the resolved working directory (`spec/format/parameters.md`), for a
/// request: a path that breaks its declaration, or in a version 2 work command lies outside its
/// `within`, is refused before any record exists, and the preparation checks it again at
/// dispatch. A preview reports the same fact as unresolved.
pub(crate) fn check_paths(
    shared: &Shared,
    entry: &Entry,
    bound: &Bound,
    protection: &Protection,
) -> Result<(), Box<ProtocolError>> {
    let Some(command) = process_command(entry) else {
        return Ok(());
    };
    let reach = crate::access::reach(shared.access.check(), protection.clone());
    let Ok(cwd) = paths::resolve_cwd(&command.frontmatter.cwd, &shared.user, &reach) else {
        return Ok(());
    };
    let declarations = command.frontmatter.params.clone().unwrap_or_default();
    paths::check_inputs(&declarations, bound, &cwd, &reach).map_err(bind_error)?;
    if let Some(version_2) = entry.version_2.as_deref() {
        let declarations = version_2.frontmatter.params.clone().unwrap_or_default();
        paths::check_within(&declarations, bound, &cwd, &shared.user, &reach)
            .map_err(bind_error)?;
    }
    Ok(())
}

pub async fn run_preview(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(run_preview_inner(shared, caller, params).await)
}

/// `run.preview`: the invocation described from known state. It reads the chain and the file
/// system, starts nothing, and records nothing.
async fn run_preview_inner(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let raw = params;
    let params: InvocationParams = parse_params(params)?;
    let catalogue = shared.catalogue();
    let (entry, conflict) = resolve_identified(caller, &catalogue, &params.command)?;
    availability(&catalogue, entry, &conflict)?;
    refuse_service(entry)?;
    // A work command is previewed as `run.request` binds it, and a flow as its own boundary
    // reads it.
    let bound = match entry.version_2.as_deref() {
        Some(command) if command.kind == v2::Kind::Work => {
            bind_work_inputs(entry, command, raw, &params)?
        }
        Some(command) if command.kind == v2::Kind::Flow => {
            return crate::flows::preview::describe(shared, caller, entry, raw, &params).await;
        }
        Some(_) => return Err(crate::flows::request::service_only()),
        None => bind_inputs(entry, &params)?,
    };
    let (records, integrity, profile_rows, exported, keyed, declined) = shared
        .with_store(|store| {
            Ok::<_, String>((
                store.records().map_err(|e| e.to_string())?,
                store.integrity(),
                store.profiles().map_err(|e| e.to_string())?,
                store.exported_commands().map_err(|e| e.to_string())?,
                store.keyed_commands().map_err(|e| e.to_string())?,
                store.declined_revisions().map_err(|e| e.to_string())?,
            ))
        })
        .await
        .map_err(internal)?
        .map_err(internal)?;
    let full_disk_access = shared.access.check();
    let reach = crate::access::reach(
        full_disk_access,
        crate::access::protection(&records, integrity, &shared.user.home),
    );
    let facts = Facts {
        entry,
        conflict: &conflict,
        records: &records,
        integrity,
        principal_id: &caller.principal.principal_id,
        schedule_id: None,
        bound: &bound,
        active_runs: &[],
        queued: 0,
        commitment_key: &shared.commitment_key(),
        user: &shared.user,
        bash_dir: shared.bash_dir.as_deref(),
        profiles: &profile_rows,
        session: &shared.session,
        captured_digest: None,
        full_disk_access,
        queue_limit: shared.limits.queued(),
        basis: None,
        proposal: false,
        step: None,
        run_dir: None,
        unapproved: crate::executor::unapproved(shared, &exported, &keyed, &declined),
    };
    let forecast = gates::forecast(&facts)?;
    // The fingerprint `run.request` would bind from the same facts, so the app can tell that the
    // run it asks for is the one the person saw (`spec/policy/decisions.md`, a run the person
    // asks for in the app). A preparation that fails has none.
    let invocation_fingerprint = gates::evaluate(&facts)
        .ok()
        .map(|prepared| prepared.fingerprint);
    let definition = &forecast.definition;
    let command_id = entry.id.clone().unwrap_or_default();
    let state_dir = shared.paths.state_dir_of(&command_id);
    // The profiles as a grant would give them: each stored one at its current revision, or a
    // preset at the revision its first grant stores. A name that is neither contributes nothing
    // and is an unresolved `profile` fact, and the admission gate's forecast says the command
    // can't run.
    let chain = ChainView::new(&records);
    let mut resolved_profiles = Vec::new();
    let mut unresolved_profiles = Vec::new();
    for name in definition
        .command
        .frontmatter
        .profiles
        .clone()
        .unwrap_or_default()
    {
        match profiles::resolve(&name, &profile_rows, &chain).map_err(internal)? {
            Some(resolved) => resolved_profiles.push(resolved),
            None => unresolved_profiles.push(Unresolved {
                fact: UnresolvedFact::Profile,
                field: None,
                reason: format!("No profile is named {name}: it is neither stored nor shipped."),
            }),
        }
    }
    let granted: Vec<Granted<'_>> = resolved_profiles
        .iter()
        .map(|resolved| Granted {
            name: &resolved.name,
            profile: &resolved.profile,
        })
        .collect();
    let preview_facts = preview::Facts {
        user: &shared.user,
        bash_dir: shared.bash_dir.as_deref(),
        state_dir: Some(&state_dir),
        grants: Grants {
            session: &shared.session,
            profiles: &granted,
        },
        reach: &reach,
    };
    let description = match &definition.version_2 {
        Some(version_2) => preview::describe_work(
            &definition.command,
            &version_2.params,
            &bound,
            &preview_facts,
        ),
        None => preview::describe(&definition.command, &bound, &preview_facts),
    }
    .map_err(|error| match error {
        preview::PreviewError::Argv(_) => error::simple(
            "command_invalid",
            "The argv block references an unbound parameter.",
        ),
        preview::PreviewError::Environment(error) => {
            error::simple("command_invalid", error.to_string())
        }
    })?;
    if description.known_size > INVOCATION_LIMIT {
        return Err(gates::too_large(description.known_size));
    }
    let frontmatter = &definition.command.frontmatter;
    let result = RunPreviewResult {
        simulated: false,
        command: PreviewCommand {
            id: command_id,
            root: entry.root.name.clone(),
            name: frontmatter.name.clone(),
            full_file_revision: definition.full_file_revision.clone(),
            executable_digest: definition.executable_digest.clone(),
            schema_digest: definition.schema_digest.clone(),
        },
        authored: PreviewAuthored {
            title: frontmatter.title.clone(),
            risk: frontmatter.risk.into(),
            effects: definition
                .version_2
                .as_ref()
                .map(|version_2| version_2.effects),
            outputs: definition
                .version_2
                .as_ref()
                .and_then(|version_2| version_2.outputs.as_ref())
                .map(serde_json::to_value)
                .transpose()
                .map_err(|e| internal(format!("outputs: {e}")))?,
        },
        inputs: gates::masked_inputs(&bound),
        resolved: Resolved {
            runner: description.runner.into(),
            cwd: description
                .cwd
                .map(|path| path.to_string_lossy().into_owned()),
            executable: description
                .executable
                .map(|path| path.to_string_lossy().into_owned()),
            argv: description
                .argv
                .into_iter()
                .map(|argument| match argument {
                    preview::Argument::Text(text) => ArgvItem::Text(text),
                    preview::Argument::Masked { param } => ArgvItem::Masked(Masked {
                        masked: true,
                        param: Some(param),
                    }),
                })
                .collect(),
            environment: description
                .environment
                .into_iter()
                .map(|variable| ResolvedEnv {
                    name: variable.name,
                    source: match variable.source {
                        preview::Source::Baseline => EnvSource::Baseline,
                        preview::Source::Profile => EnvSource::Profile,
                        preview::Source::Literal => EnvSource::Literal,
                        preview::Source::Secret => EnvSource::Secret,
                        preview::Source::Param => EnvSource::Param,
                    },
                    profile: variable.profile,
                    slot: variable.slot,
                    value: variable.value,
                })
                .collect(),
            profiles: resolved_profiles
                .iter()
                .map(|resolved| ProfileUse {
                    name: resolved.name.clone(),
                    revision: resolved.revision,
                })
                .collect(),
            timeout_seconds: u64::from(description.timeout_seconds),
        },
        unresolved: unresolved_profiles
            .into_iter()
            .chain(description.unresolved.into_iter().map(|unresolved| {
                Unresolved {
                    fact: match unresolved.fact {
                        preview::Fact::Cwd => UnresolvedFact::Cwd,
                        preview::Fact::Executable => UnresolvedFact::Executable,
                        preview::Fact::PathInput => UnresolvedFact::PathInput,
                        preview::Fact::Secret => UnresolvedFact::Secret,
                        preview::Fact::InputFile => UnresolvedFact::InputFile,
                    },
                    field: unresolved
                        .param
                        .map(|param| format!("/params/inputs/{param}")),
                    reason: unresolved.reason,
                }
            }))
            .collect(),
        gates: forecast
            .gates
            .into_iter()
            .map(|gate| GateResult {
                gate: gate.gate,
                status: match gate.status {
                    ForecastStatus::Pass => GateStatus::Pass,
                    ForecastStatus::Fail => GateStatus::Fail,
                    ForecastStatus::Unknown => GateStatus::Unknown,
                },
                code: gate.code,
                details: gate.details,
            })
            .collect(),
        invocation_fingerprint,
        confirmation: None,
        flow: None,
    };
    let result = RunPreviewResult {
        confirmation: PreviewConfirmation::of(&result.gates),
        ..result
    };
    to_map(&result)
}

pub(crate) fn new_id(shared: &Shared, prefix: &str) -> Result<String, Box<ProtocolError>> {
    let mut random = [0u8; 10];
    crate::platform::random_bytes(&mut random).map_err(|e| internal(e.to_string()))?;
    Ok(ids::encode(prefix, shared.now_ms(), &random))
}

pub async fn run_request(shared: &Arc<Shared>, caller: &Caller, request: &Request) -> Answer {
    let request_id = request.request_id.clone();
    let mut answer = Answer {
        result: Err(error::simple("internal_error", "unset")),
        request_id: request_id.clone(),
        deduplicated: Some(false),
    };
    let Some(request_id) = request_id else {
        answer.result = Err(error::error(
            "invalid_envelope",
            "run.request carries a request_id.",
            Some("/request_id"),
            json!({}),
        ));
        return answer;
    };
    answer.result = run_request_inner(
        shared,
        caller,
        request,
        &request_id,
        &mut answer.deduplicated,
        None,
    )
    .await;
    answer
}

/// The run request `decision.take_offer` makes (`spec/policy/decisions.md`): `run.request` of
/// the offer's child for the app principal, under a request ID of its own, with the offer
/// marked taken in the commit that records the run, so it is taken once. `request` carries the
/// child's ID and the offer's inputs as `run.request` parameters. An offer no longer open when
/// the commit reads it is `offer_closed`, and nothing is recorded; nor is it when a run of the
/// child is ahead, which answers `already_running` and leaves the offer open. A version 2 child is
/// requested as its own `run.request` requests one, taking the offer in the same commit.
pub(crate) async fn take_offer_request(
    shared: &Arc<Shared>,
    request: &Request,
    offer_id: &str,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let caller = Caller {
        principal: crate::session::app_principal(),
    };
    let request_id = new_id(shared, "req_")?;
    let mut deduplicated = None;
    run_request_inner(
        shared,
        &caller,
        request,
        &request_id,
        &mut deduplicated,
        Some(offer_id),
    )
    .await
}

async fn run_request_inner(
    shared: &Arc<Shared>,
    caller: &Caller,
    request: &Request,
    request_id: &str,
    deduplicated: &mut Option<bool>,
    taking: Option<&str>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: InvocationParams = parse_params(&request.params)?;
    let catalogue = shared.catalogue();
    let (entry, conflict) = resolve_identified(caller, &catalogue, &params.command)?;
    // A flow's run is requested as one, which its own gates decide, and a service's is refused;
    // a version 2 work command's is requested as a version 1 command's is.
    if let (Some(command_id), Some(command)) = (&entry.id, entry.version_2.as_deref())
        && command.kind != v2::Kind::Work
    {
        let answered = crate::flows::request::answer(
            shared,
            caller,
            &request.params,
            request_id,
            command_id,
            taking,
        )
        .await;
        *deduplicated = answered.deduplicated;
        return answered.result;
    }
    // An unavailable command's request is recorded and refused at the valid-definition gate
    // without its inputs: the run records none, and no other gate runs, so a file that returns
    // at the path before the gate reads it is never run with inputs nobody bound.
    let unavailable = availability(&catalogue, entry, &conflict).err();
    let bound = if unavailable.is_none() {
        let bound = match entry.version_2.as_deref() {
            Some(command) => bind_work_inputs(entry, command, &request.params, &params)?,
            None => bind_inputs(entry, &params)?,
        };
        let records = shared
            .with_store(|store| store.records())
            .await
            .map_err(internal)?
            .map_err(|e| internal(e.to_string()))?;
        check_paths(shared, entry, &bound, &shared.protection(&records))?;
        bound
    } else {
        Bound::new()
    };

    let now = shared.now_ms();
    let run_id = new_id(shared, "run_")?;
    let run_dir = shared.paths.run_dir_of(&run_id);
    let confirmation_id = new_id(shared, "cfm_")?;
    let params_digest =
        digests::sha256_hex(Value::Object(request.params.clone()).to_string().as_bytes());
    let new_run = NewRun {
        run_id: run_id.clone(),
        command_id: entry.id.clone().unwrap_or_default(),
        root_id: entry.root.root_id.clone(),
        path: entry.path.clone(),
        name: entry.name.clone().unwrap_or_default(),
        title: entry.title.clone(),
        principal_id: caller.principal.principal_id.clone(),
        request_id: request_id.to_owned(),
        requested_at: now,
        full_file_revision: entry.full_file_revision.clone().unwrap_or_default(),
        executable_digest: entry.executable_digest.clone().unwrap_or_default(),
        schema_digest: entry.schema_digest.clone().unwrap_or_default(),
        inputs_json: serde_json::to_string(&gates::masked_inputs(&bound)).unwrap_or_default(),
        flow: false,
    };
    let store_request = StoreRequest {
        principal_id: caller.principal.principal_id.clone(),
        request_id: request_id.to_owned(),
        op: request.op.clone(),
        params_digest,
        submitted_at: now,
    };
    shared
        .preparations
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(run_id.clone(), bound.clone());

    let decide_with = Arc::clone(shared);
    let decide_catalogue = Arc::clone(&catalogue);
    let entry_index = catalogue
        .entries
        .iter()
        .position(|e| std::ptr::eq(e, entry))
        .unwrap_or(0);
    let conflict_ids: Vec<usize> = conflict
        .iter()
        .filter_map(|c| catalogue.entries.iter().position(|e| std::ptr::eq(e, *c)))
        .collect();
    let principal_id = caller.principal.principal_id.clone();
    let expires_at = now.saturating_add(
        crate::presence_settings::lifetime_read(
            shared,
            entry.id.clone().unwrap_or_default(),
            Some(principal_id.clone()),
        )
        .await,
    );
    let run_id_for_error = run_id.clone();
    let offer = taking.map(str::to_owned);
    let outcome = shared
        .with_store(move |store| {
            // A drain answered before this hold on the store records nothing: `decision.drain`
            // sets its flag in a hold of its own, so a request either commits before the drain's
            // answer or is refused (`spec/policy/decisions.md`, draining).
            if decide_with.is_draining() {
                return (Ok(None), Some(crate::session::draining()));
            }
            // A confirmation that can no longer be used ends first, so its run stops holding the
            // command's active slot.
            if let Err(error) = confirmations::settle(&decide_with, store, now) {
                return (Err(error), None);
            }
            if let Err(error) = crate::unapproved::store_presets(
                &decide_with,
                store,
                &decide_catalogue,
                &decide_catalogue.entries[entry_index],
                now,
            ) {
                return (Err(error), None);
            }
            let mut refusal: Option<Box<ProtocolError>> = None;
            // A run of the offer's child is ahead: the offer stays open and nothing is recorded.
            let left_open = std::cell::Cell::new(false);
            let decide = |facts: &overcoil_store::runs::RequestFacts| {
                let shared = &decide_with;
                let entry = &decide_catalogue.entries[entry_index];
                let conflict: Vec<&Entry> = conflict_ids
                    .iter()
                    .map(|i| &decide_catalogue.entries[*i])
                    .collect();
                let facts = Facts {
                    entry,
                    conflict: &conflict,
                    records: &facts.records,
                    integrity: facts.integrity,
                    principal_id: &principal_id,
                    schedule_id: None,
                    bound: &bound,
                    active_runs: &facts.active_runs,
                    queued: facts.queued,
                    commitment_key: &shared.commitment_key(),
                    user: &shared.user,
                    bash_dir: shared.bash_dir.as_deref(),
                    profiles: &facts.profiles,
                    session: &shared.session,
                    captured_digest: None,
                    full_disk_access: shared.access.check(),
                    queue_limit: shared.limits.queued(),
                    basis: None,
                    proposal: false,
                    step: None,
                    run_dir: Some(&run_dir),
                    unapproved: crate::executor::unapproved(
                        shared,
                        &facts.exported,
                        &facts.keyed,
                        &facts.declined,
                    ),
                };
                // The invocation gate does not refuse at the request: a run no scope covers
                // waits for the person. The boundary checks follow it.
                let decided = match unavailable {
                    Some(refusal) => Err(refusal),
                    None => gates::evaluate(&facts).and_then(|prepared| {
                        gates::at_request(&facts, &prepared.command.frontmatter.name)?;
                        gates::full_disk_access(&prepared)?;
                        gates::volume(&prepared)?;
                        Ok(prepared)
                    }),
                };
                if let Ok(prepared) = &decided {
                    crate::executor::hold_basis(
                        shared,
                        &run_id_for_error,
                        prepared.without_approval,
                    );
                }
                match decided {
                    Err(mut error) => {
                        if crate::flows::person::leaves_open(offer.as_deref(), &error) {
                            left_open.set(true);
                        } else {
                            error.details.insert(
                                "run_id".to_owned(),
                                Value::String(run_id_for_error.clone()),
                            );
                        }
                        let error_json = serde_json::to_string(&error).unwrap_or_default();
                        refusal = Some(error);
                        RequestDecision::Rejected { error_json }
                    }
                    Ok(prepared) if prepared.covered => RequestDecision::Queued,
                    Ok(prepared) => RequestDecision::AwaitingConfirmation(NewConfirmation {
                        confirmation_id,
                        fingerprint: prepared.fingerprint,
                        policy: if prepared.policy == Policy::ConfirmTarget {
                            ConfirmationPolicy::ConfirmTarget
                        } else {
                            ConfirmationPolicy::Confirm
                        },
                        target_json: serde_json::to_string(&prepared.target)
                            .unwrap_or_else(|_| "null".to_owned()),
                        created_at: now,
                        expires_at,
                    }),
                }
            };
            let outcome = match offer.as_deref() {
                None => store
                    .request_run(&store_request, &new_run, decide, &mut runs::never)
                    .map(Some),
                Some(offer_id) => store
                    .take_offer(
                        offer_id,
                        &store_request,
                        &new_run,
                        |facts| {
                            let decision = decide(facts);
                            (!left_open.get()).then_some(decision)
                        },
                        &mut overcoil_store::flows::never,
                    )
                    .map(|taken| match taken {
                        overcoil_store::flows::TakeOutcome::NotOpen
                        | overcoil_store::flows::TakeOutcome::LeftOpen => None,
                        overcoil_store::flows::TakeOutcome::Request(outcome) => Some(outcome),
                    }),
            };
            (outcome, refusal)
        })
        .await
        .map_err(internal)?;
    let (outcome, refusal) = outcome;
    // Nothing was recorded: the drain's refusal, an offer left open behind a run of its child, or
    // one no longer open.
    let Some(outcome) = outcome.map_err(|e| internal(e.to_string()))? else {
        shared
            .preparations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run_id);
        if let Some(refusal) = refusal {
            return Err(refusal);
        }
        return Err(
            crate::flows::person::offer_closed_now(shared, taking.unwrap_or_default()).await,
        );
    };
    match outcome {
        RequestOutcome::Conflict { op } => {
            shared
                .preparations
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&run_id);
            Err(error::error(
                "request_id_conflict",
                "This request ID was used with different parameters.",
                Some("/request_id"),
                json!({"op": op}),
            ))
        }
        RequestOutcome::Replayed(earlier) => {
            *deduplicated = Some(true);
            shared
                .preparations
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&run_id);
            if let Some(rejection) = &earlier.rejection_json {
                return Err(serde_json::from_str(rejection).unwrap_or_else(|_| {
                    error::simple("internal_error", "The earlier rejection could not be read.")
                }));
            }
            to_map(&RunRequestResult {
                run_id: earlier.run_id.clone(),
                state: run_state(&earlier.state),
                command: summary(entry),
                requested_at: to_time(earlier.requested_at),
                confirmation_expires_at: None,
            })
        }
        RequestOutcome::Created { state } => {
            if let Some(refusal) = refusal {
                shared
                    .preparations
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&run_id);
                return Err(refusal);
            }
            let confirmation_expires_at = if state == "awaiting_confirmation" {
                // The person is asked in the app; the helper says so (decision 0009). The notice
                // names the command and never an input.
                shared
                    .post_waiting_run(
                        &run_id,
                        entry
                            .title
                            .as_deref()
                            .or(entry.name.as_deref())
                            .unwrap_or(&entry.path),
                    )
                    .await;
                Some(to_time(expires_at))
            } else {
                None
            };
            shared.executor.notify_one();
            to_map(&RunRequestResult {
                run_id,
                state: run_state(&state),
                command: summary(entry),
                requested_at: to_time(now),
                confirmation_expires_at,
            })
        }
    }
}

pub(crate) async fn visible_run(
    shared: &Arc<Shared>,
    caller: &Caller,
    run_id: String,
) -> Result<RunRow, Box<ProtocolError>> {
    reached_run(shared, caller, run_id)
        .await
        .map(|(run, _)| run)
}

/// The run with how the caller reaches it, or `run_not_found` for one it can't read.
pub(crate) async fn reached_run(
    shared: &Arc<Shared>,
    caller: &Caller,
    run_id: String,
) -> Result<(RunRow, Reach), Box<ProtocolError>> {
    reached_with_origin(shared, caller, run_id)
        .await
        .map(|(run, _, reach)| (run, reach))
}

/// The most step parents a run's origin is followed through: a step run under sub-flows nested
/// to the format's depth of 3 has four.
const ORIGIN_DEPTH: usize = 8;

/// A run's origin (`spec/protocol/operations.md`, whose run it is): the run itself unless a flow
/// requested it, and otherwise the origin of the flow run its parent names.
pub(crate) fn origin_of(
    store: &overcoil_store::open::Store,
    run: &RunRow,
) -> Result<RunRow, overcoil_store::chain::StoreError> {
    let mut origin = run.clone();
    for _ in 0..ORIGIN_DEPTH {
        if origin.requested_by != "flow" {
            break;
        }
        let Some(parent) = store.step_parent(&origin.run_id)? else {
            break;
        };
        let Some(row) = store.run(&parent.instance.flow_run_id)? else {
            break;
        };
        origin = row;
    }
    Ok(origin)
}

/// The run, its origin and how the caller reaches it, which reading and cancelling follow from
/// the origin, or `run_not_found` for one it can't read.
pub(crate) async fn reached_with_origin(
    shared: &Arc<Shared>,
    caller: &Caller,
    run_id: String,
) -> Result<(RunRow, RunRow, Reach), Box<ProtocolError>> {
    let rows = shared
        .with_store(move |store| {
            store.run(&run_id)?.map_or(Ok(None), |run| {
                origin_of(store, &run).map(|origin| Some((run, origin)))
            })
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    match rows.and_then(|(run, origin)| caller.reach(&origin).map(|reach| (run, origin, reach))) {
        Some(reached) => Ok(reached),
        None => Err(error::simple("run_not_found", "No run has that ID.")),
    }
}

/// A run the caller reaches only so far that `op` doesn't serve it: `capability_denied` naming
/// what would serve it (`crate::observation::serves`).
pub(crate) fn served(op: OperationName, reach: Reach) -> Result<(), Box<ProtocolError>> {
    observation::serves(op, reach).map_err(|capability| {
        error::error(
            "capability_denied",
            format!(
                "Reading a scheduled run\u{2019}s output or files needs {}.",
                capability.as_str()
            ),
            None,
            json!({"capability": capability.as_str()}),
        )
    })
}

fn stream_capture(capture: overcoil_store::runs::StreamCapture) -> StreamCapture {
    StreamCapture {
        captured_bytes: capture.captured_bytes,
        total_bytes: capture.total_bytes,
        truncated: capture.truncated,
    }
}

/// The environment a dispatch record's prepared invocation holds, as `run.status` reports it:
/// names, sources, profiles and slots, and never a value, because the store holds none.
pub(crate) fn recorded_environment(invocation: &PreparedInvocation) -> Vec<ResolvedEnv> {
    invocation
        .env
        .iter()
        .flatten()
        .map(|entry| ResolvedEnv {
            name: entry.name.clone(),
            source: match entry.source {
                StoredEnvSource::Baseline => EnvSource::Baseline,
                StoredEnvSource::Profile => EnvSource::Profile,
                StoredEnvSource::Param => EnvSource::Param,
                StoredEnvSource::Literal => EnvSource::Literal,
                StoredEnvSource::Secret => EnvSource::Secret,
            },
            profile: entry.profile.clone(),
            slot: entry.slot.clone(),
            value: None,
        })
        .collect()
}

/// What a dispatch record's prepared invocation says its run was given: `Some(None)` before the
/// boundary and for a flow's own run, which has no process, and none for an invocation recorded
/// before the responsibility was kept.
fn recorded_access(invocation: Option<&PreparedInvocation>) -> Option<Option<RunAccess>> {
    let Some(invocation) = invocation else {
        return Some(None);
    };
    if invocation.children.is_some() {
        return Some(None);
    }
    let responsibility = invocation
        .basis
        .eligibility
        .as_ref()?
        .iter()
        .find(|evidence| evidence.command_id == invocation.command.id)?
        .responsibility?;
    let mut secrets: Vec<String> = invocation
        .env
        .iter()
        .flatten()
        .filter_map(|entry| entry.slot.clone())
        .collect();
    secrets.sort();
    secrets.dedup();
    Some(Some(RunAccess {
        full_disk_access: responsibility == overcoil_store::invocation::Responsibility::Overcoil,
        secrets,
        profiles: invocation
            .profiles
            .iter()
            .flatten()
            .map(|used| used.name.clone())
            .collect(),
    }))
}

/// The engine-observed process outcome a run's row holds, or none before a process outcome
/// exists.
pub(crate) fn process_outcome(row: &RunRow) -> Option<ProcessOutcome> {
    let empty = StreamCapture {
        captured_bytes: 0,
        total_bytes: 0,
        truncated: false,
    };
    row.duration_ms.map(|duration_ms| ProcessOutcome {
        exit_code: row.exit_code,
        signal: row.signal.clone(),
        spawn_error: row.spawn_error.clone(),
        duration_ms,
        stdout: row.stdout.map_or(empty.clone(), stream_capture),
        stderr: row.stderr.map_or(empty, stream_capture),
    })
}

/// The task outcome a run's row holds, or none before the result file was read. The status is
/// the valid file's own, or `failed` for a command whose outputs the engine didn't accept, and
/// never derived from the process outcome; whether outputs were accepted is present only for a
/// command or a flow that declares them.
pub(crate) fn task_outcome(row: &RunRow) -> Option<TaskOutcome> {
    row.result_file.as_deref().map(|state| TaskOutcome {
        outputs_accepted: row.outputs_accepted,
        status: row.result_status.as_deref().and_then(|status| {
            TaskStatus::ALL
                .iter()
                .copied()
                .find(|s| s.as_str() == status)
        }),
        result_file: ResultFileState::ALL
            .iter()
            .copied()
            .find(|s| s.as_str() == state)
            .unwrap_or(ResultFileState::Missing),
    })
}

/// A stored output chunk as the protocol carries it.
pub(crate) fn chunk_of(row: overcoil_store::runs::OutputRow) -> Chunk {
    let stream = if row.stream == "stderr" {
        Stream::Stderr
    } else {
        Stream::Stdout
    };
    match row.data {
        Some(bytes) => {
            let (encoding, data) = encoded(bytes);
            Chunk::Data {
                stream,
                seq: row.seq,
                offset: row.offset,
                length: row.length,
                encoding,
                data,
                redacted: row.redacted.unwrap_or(false),
            }
        }
        None => Chunk::Gap {
            stream,
            seq: row.seq,
            offset: row.offset,
            length: row.length,
        },
    }
}

fn run_object(shared: &Shared, caller: &Caller, row: RunRow, facts: RecordFacts) -> Run {
    let invocation = facts.invocation.as_ref();
    let root = shared
        .roots()
        .iter()
        .find(|registered| registered.root.root_id == row.root_id)
        .map_or(row.root_id.clone(), |registered| {
            registered.root.name.clone()
        });
    let inputs: ProtocolInputs = serde_json::from_str(&row.inputs_json).unwrap_or_default();
    let process_outcome = process_outcome(&row);
    let task_outcome = task_outcome(&row);
    let own = row.principal_id.as_deref() == Some(&caller.principal.principal_id);
    // A flow's run carries `flow` from its request on, as the run recorded it: before its
    // boundary it has no row past the boundary yet, so every member is null.
    let flow = facts.flow.or_else(|| {
        row.flow.then_some(RunFlow {
            deadline_at: None,
            continued_past_failure: None,
            requester_withdrawn_at: None,
            stop: None,
        })
    });
    Run {
        run_id: row.run_id,
        command: CommandSummary {
            id: row.command_id,
            root,
            name: row.name,
            title: row.title,
        },
        requested_by: RequestedBy {
            kind: match row.requested_by.as_str() {
                "schedule" => RequesterKind::Schedule,
                "verification" => RequesterKind::Verification,
                "flow" => RequesterKind::Flow,
                _ => RequesterKind::Principal,
            },
            principal_id: row.principal_id,
            principal_name: facts.requester.name,
            principal_kind: facts.requester.kind,
            schedule_id: row.schedule_id,
            verification_id: row.verification_id,
        },
        request_id: if own { row.request_id } else { None },
        state: run_state(&row.state),
        requested_at: to_time(row.requested_at),
        started_at: row.started_at.map(to_time),
        ended_at: row.ended_at.map(to_time),
        full_file_revision: row.full_file_revision,
        executable_digest: row.executable_digest,
        inputs,
        process_outcome,
        task_outcome,
        rejection: row
            .rejection_json
            .as_deref()
            .and_then(|json| serde_json::from_str(json).ok()),
        cancellation: row.cancel_requested_at.map(|requested_at| Cancellation {
            requested_at: to_time(requested_at),
            principal_id: row.cancel_principal_id,
            before_dispatch: row.cancel_before_dispatch.unwrap_or(false),
        }),
        last_output_seq: row.last_output_seq,
        bash_version: row.bash_version,
        state_started_empty: row.state_started_empty,
        environment: invocation.map(recorded_environment),
        policy: invocation.map(|invocation| match invocation.policy {
            overcoil_store::policy::Policy::AllowScoped => RunPolicy::AllowScoped,
            overcoil_store::policy::Policy::Confirm => RunPolicy::Confirm,
            overcoil_store::policy::Policy::ConfirmTarget => RunPolicy::ConfirmTarget,
        }),
        working_directory: invocation.and_then(|invocation| invocation.cwd.clone()),
        accepted_exit_codes: row.accepted_exit_codes,
        timeout_seconds: invocation.map(|invocation| u64::from(invocation.timeout_seconds)),
        admission: facts.admission,
        access: recorded_access(invocation),
        scope_kind: facts.scope_kind,
        confirmation: facts.confirmation,
        payloads: facts.payloads,
        parent: facts.parent,
        offer: facts.offer,
        item_label: facts.item_label,
        flow,
    }
}

pub async fn run_status(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: RunParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let row = match visible_run(shared, caller, params.run_id).await {
        Ok(row) => row,
        Err(e) => return answer(Err(e)),
    };
    let read = row.clone();
    let facts = match shared
        .with_store(move |store| RecordFacts::read(store, &read))
        .await
    {
        Ok(Ok(facts)) => facts,
        Ok(Err(e)) => return answer(Err(internal(e.to_string()))),
        Err(e) => return answer(Err(internal(e))),
    };
    answer(to_map(&RunStatusResult {
        run: run_object(shared, caller, row, facts),
    }))
}

use overcoil_store::runs::is_terminal;

pub async fn run_output(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: RunOutputParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let limit = params.limit.unwrap_or(200);
    if !(1..=1000).contains(&limit) {
        return answer(Err(error::error(
            "invalid_params",
            "The limit is between 1 and 1000.",
            Some("/params/limit"),
            json!({}),
        )));
    }
    if params.streams.as_ref().is_some_and(Vec::is_empty) {
        return answer(Err(error::error(
            "invalid_params",
            "streams names at least one stream.",
            Some("/params/streams"),
            json!({}),
        )));
    }
    let row = match reached_run(shared, caller, params.run_id.clone())
        .await
        .and_then(|(row, reach)| served(OperationName::RunOutput, reach).map(|()| row))
    {
        Ok(row) => row,
        Err(e) => return answer(Err(e)),
    };
    // The run's output is gone, removed by retention or never kept for a command that keeps
    // metadata only; its sequence numbers and byte counts stay in `run.status`.
    if row.payloads_expired_at.is_some() {
        return answer(Err(error::error(
            "payload_expired",
            "This run\u{2019}s output is no longer kept; its outcome and byte counts remain.",
            Some("/params/run_id"),
            json!({"payload": "output"}),
        )));
    }
    let after_seq = params.after_seq.unwrap_or(0);
    let streams: Option<Vec<String>> = params
        .streams
        .map(|streams| streams.iter().map(|s| s.as_str().to_owned()).collect());
    let run_id = params.run_id.clone();
    let limit_usize = usize::try_from(limit).unwrap_or(200);
    let read = shared
        .with_store(move |store| {
            store.output(
                &run_id,
                after_seq,
                limit_usize,
                streams.as_deref(),
                OUTPUT_RESPONSE_BYTES,
            )
        })
        .await
        .map_err(internal)
        .and_then(|read| read.map_err(|e| internal(e.to_string())));
    let (rows, more) = match read {
        Ok(read) => read,
        Err(e) => return answer(Err(e)),
    };
    let mut next_seq = after_seq;
    let chunks: Vec<Chunk> = rows
        .into_iter()
        .map(|row| {
            next_seq = row.seq;
            chunk_of(row)
        })
        .collect();
    answer(to_map(&RunOutputResult {
        chunks,
        next_seq,
        complete: is_terminal(&row.state) && !more && next_seq >= row.last_output_seq,
    }))
}

/// `run.cancel` (`ARCHITECTURE.md` section 5.6). A run before the dispatch boundary is cancelled in one
/// transaction: nothing starts, its confirmation is invalidated and its preparation dropped. For
/// a run past the boundary the cancellation is recorded, and once that commit returns the
/// executor is asked to stop the run's process group; the finish transaction settles its state.
pub async fn run_cancel(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(run_cancel_inner(shared, caller, params).await)
}

async fn run_cancel_inner(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: RunCancelParams = parse_params(params)?;
    if let Some(Some(items)) = &params.items
        && (items.len() > ITEMS_PATH_MAX || items.iter().any(|index| *index > ITEM_INDEX_MAX))
    {
        return Err(error::error(
            "invalid_params",
            format!(
                "items holds at most {ITEMS_PATH_MAX} indexes, each from 0 to {ITEM_INDEX_MAX}."
            ),
            Some("/params/items"),
            json!({}),
        ));
    }
    match (params.step.clone().flatten(), &params.items) {
        (Some(step), _) => {
            return crate::flows::steps::cancel_step(shared, caller, &params, &step).await;
        }
        (None, Some(Some(_))) => {
            return Err(error::error(
                "invalid_params",
                "items needs a step.",
                Some("/params/items"),
                json!({}),
            ));
        }
        (None, _) => {}
    }
    let (_, origin, _) = reached_with_origin(shared, caller, params.run_id.clone()).await?;
    if let Err(capability) =
        observation::cancels(&caller.principal.capabilities, caller.requested(&origin))
    {
        return Err(error::error(
            "capability_denied",
            format!(
                "Cancelling a run another requested needs {}.",
                capability.as_str()
            ),
            None,
            json!({"capability": capability.as_str()}),
        ));
    }
    let at = shared.now_ms();
    let principal = caller.principal.principal_id.clone();
    let run_id = params.run_id.clone();
    let held = Arc::clone(shared);
    let cancelled = shared
        .with_store(move |store| crate::executor::cancel(&held, store, &run_id, &principal, at))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let outcome = match cancelled {
        crate::executor::Cancelled::Routed(routed) => {
            return to_map(&RunCancelResult {
                run_id: routed.row.run_id.clone(),
                state: run_state(&routed.row.state),
                cancel: if routed.already {
                    CancelOutcome::AlreadyRequested
                } else {
                    CancelOutcome::Requested
                },
                before_dispatch: Some(routed.before_dispatch),
                step_runs: None,
            });
        }
        crate::executor::Cancelled::Run(outcome) => outcome,
    };
    let (row, cancel, before_dispatch) = match outcome {
        runs::CancelOutcome::NotFound => {
            return Err(error::simple("run_not_found", "No run has that ID."));
        }
        runs::CancelOutcome::Cancelled(row) => (row, CancelOutcome::Requested, Some(true)),
        runs::CancelOutcome::Recorded(row) => (row, CancelOutcome::Requested, Some(false)),
        runs::CancelOutcome::AlreadyRequested(row) => {
            let before = row.cancel_before_dispatch;
            (row, CancelOutcome::AlreadyRequested, before)
        }
        runs::CancelOutcome::NotNeeded(row) => (row, CancelOutcome::NotNeeded, None),
    };
    to_map(&RunCancelResult {
        run_id: row.run_id.clone(),
        state: run_state(&row.state),
        cancel,
        before_dispatch,
        step_runs: None,
    })
}

/// `log.read`: the runtime log's newest matching entries, oldest first
/// (`spec/storage/runtime-log.md`, reading it). The files are read off the async threads.
pub async fn log_read(shared: &Arc<Shared>, params: &Map<String, Value>) -> Answer {
    let params: overcoil_protocol::ops::LogReadParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let invalid = |message: &str, field: &str| {
        answer(Err(error::error(
            "invalid_params",
            message,
            Some(field),
            json!({}),
        )))
    };
    let max = crate::runtime_log::READ_LINES_MAX;
    if params
        .lines
        .is_some_and(|lines| !(1..=max).contains(&lines))
    {
        return invalid("lines is between 1 and 1000.", "/params/lines");
    }
    if let Some(events) = &params.events {
        let unique: HashSet<_> = events.iter().collect();
        if events.is_empty() || unique.len() != events.len() {
            return invalid(
                "events names at least one event, each once.",
                "/params/events",
            );
        }
    }
    if let Some(Some(since)) = &params.since
        && overcoil_protocol::time::parse_time(since).is_none()
    {
        return invalid("since is a protocol time.", "/params/since");
    }
    let log = shared.log.clone();
    match tokio::task::spawn_blocking(move || log.read(&params)).await {
        Ok(result) => answer(to_map(&result)),
        Err(error) => answer(Err(internal(format!("log task: {error}")))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_protocol::decisions::{
        AdmissionForecastParams, DecisionAdmitParams, DecisionConfirmRunParams,
    };

    fn refused<T: DeserializeOwned + std::fmt::Debug>(params: Value) -> Option<String> {
        let Value::Object(params) = params else {
            panic!("parameters are an object");
        };
        let error = parse_params::<T>(&params).unwrap_err();
        assert_eq!(error.code, "invalid_params");
        error.field
    }

    fn decision(extra: &[(&str, Value)]) -> Value {
        let mut decision = json!({
            "command_id": "00000000-0000-4000-8000-0000000000f1",
            "executable_digest": "1".repeat(64),
            "schema_digest": "2".repeat(64),
            "policy": "confirm",
            "scope": null,
            "target": null,
            "profiles": [],
            "secret_grants": []
        });
        for (member, value) in extra {
            decision[*member] = value.clone();
        }
        decision
    }

    /// An unknown member is named where it is: at the top, in a nested object, or in an object
    /// of a list.
    #[test]
    fn an_unknown_member_is_named_where_it_is() {
        assert_eq!(
            refused::<AdmissionForecastParams>(decision(&[("step_choices", json!([]))])),
            Some("/params/step_choices".to_owned())
        );
        assert_eq!(
            refused::<DecisionAdmitParams>(json!({
                "decision": decision(&[("widen", json!([]))]),
                "presence": null
            })),
            Some("/params/decision/widen".to_owned())
        );
        assert_eq!(
            refused::<DecisionAdmitParams>(json!({
                "decision": decision(&[(
                    "reacknowledge",
                    json!([{"command_id": "00000000-0000-4000-8000-0000000000f2", "reconnect_schedules": []}])
                )]),
                "presence": null
            })),
            Some("/params/decision/reacknowledge/0/reconnect_schedules".to_owned())
        );
        // Two objects hold the name: the one serde reads first, `readmit` before the top's own
        // `widen`, is told apart by the members its type reads.
        assert_eq!(
            refused::<DecisionAdmitParams>(json!({
                "decision": decision(&[]),
                "readmit": [decision(&[("widen", json!([]))])],
                "presence": null,
                "widen": []
            })),
            Some("/params/readmit/0/widen".to_owned())
        );
        assert_eq!(
            refused::<DecisionAdmitParams>(json!({
                "decision": decision(&[]),
                "presence": null,
                "a/b~c": 1
            })),
            Some("/params/a~1b~0c".to_owned())
        );
    }

    fn without(mut object: Value, member: &str) -> Value {
        object.as_object_mut().unwrap().remove(member);
        object
    }

    /// A missing member is named where it belongs: at the top, in a nested object, in an object
    /// of a list, and in an object of a list in a nested object.
    #[test]
    fn a_missing_member_is_named_where_it_belongs() {
        assert_eq!(
            refused::<DecisionAdmitParams>(json!({"presence": null})),
            Some("/params/decision".to_owned())
        );
        assert_eq!(
            refused::<DecisionAdmitParams>(json!({
                "decision": without(decision(&[]), "policy"),
                "presence": null
            })),
            Some("/params/decision/policy".to_owned())
        );
        assert_eq!(
            refused::<DecisionAdmitParams>(json!({
                "decision": decision(&[]),
                "readmit": [decision(&[]), without(decision(&[]), "schema_digest")],
                "presence": null
            })),
            Some("/params/readmit/1/schema_digest".to_owned())
        );
        // The decision holds a `command_id` of its own, so only its re-acknowledgment lacks one.
        assert_eq!(
            refused::<DecisionAdmitParams>(json!({
                "decision": decision(&[("reacknowledge", json!([{}]))]),
                "presence": null
            })),
            Some("/params/decision/reacknowledge/0/command_id".to_owned())
        );
    }

    /// Past the objects tried, a missing member is named at the top.
    #[test]
    fn a_missing_member_past_the_objects_tried_is_named_at_the_top() {
        let lacking = |count: usize| {
            let acknowledged =
                vec![json!({"command_id": "00000000-0000-4000-8000-0000000000f2"}); count];
            json!({
                "decision": without(decision(&[("reacknowledge", json!(acknowledged))]), "policy"),
                "presence": null
            })
        };
        assert_eq!(
            refused::<DecisionAdmitParams>(lacking(MISSING_MEMBER_TRIES - 1)),
            Some("/params/decision/policy".to_owned())
        );
        assert_eq!(
            refused::<DecisionAdmitParams>(lacking(MISSING_MEMBER_TRIES)),
            Some("/params/policy".to_owned())
        );
    }

    /// A member missing from an internally tagged object is named in it, and an object that only
    /// lacks the name, a map of strings that takes it as a string or a tagged object that refuses
    /// it as unknown, is passed over.
    #[test]
    fn a_missing_member_is_told_apart_from_objects_that_only_lack_its_name() {
        let confirm = json!({
            "run_id": "run_01",
            "answer": "confirm",
            "invocation_fingerprint": "f",
            "target": {"kind": "inputs"}
        });
        assert_eq!(
            refused::<DecisionConfirmRunParams>(confirm.clone()),
            Some("/params/target/values".to_owned())
        );
        let mut answered = without(confirm, "run_id");
        answered["target"]["values"] = json!({"word": "w"});
        assert_eq!(
            refused::<DecisionConfirmRunParams>(answered),
            Some("/params/run_id".to_owned())
        );
    }
}
