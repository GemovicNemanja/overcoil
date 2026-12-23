//! The human decisions the approval endpoint serves: the admission of a command, the rejection
//! of a proposal with a note, the creation, edit and deletion of a profile, and the presence
//! challenge any of them may need (`spec/policy/decisions.md`, `spec/policy/presence.md`). The
//! wire shapes are the `protocol` crate's `decisions` module.
//!
//! An admission is built by the runtime from the decision and the command's current state,
//! so what is appended names exactly the file on disk: the decision's digests must equal the
//! ones the runtime computes now, the generation is one above the current one, and the root,
//! source and full-file revision come from the catalogue entry. The profiles it grants are the
//! ones the file lists, in its order, each at the revision the person saw: a stored profile's
//! current one, or the first revision of a preset no grant has stored, which this admission
//! stores in the same transaction (`spec/environment/profiles.md`). A flow's admission and
//! the flows a decision re-acknowledges are built by
//! `crate::composite` and appended with it, in the order the decision fingerprint covers.
//!
//! A profile decision is built the same way: the object passes the profile checks, the revision
//! the person saw is the stored one, and the new revision follows the highest the name ever had.
//! Every read and the append happen under the store's one writer, and a presence challenge is
//! consumed by the append transaction.
//!
//! A recovery from integrity lockdown is the one decision served in lockdown: its payload names
//! the lockdown the store observed and the person's resolution, it always needs presence, and
//! once the store has started the new chain the runtime serves from it: its roots, a catalogue
//! scanned from them, and its key for commitments (`spec/policy/chain.md`).

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, PoisonError};

use serde_json::{Map, Value, json};

use overcoil_engine::profile::{self as profile_rules, ProfileError};
use overcoil_format::{Button, EnvValue, RunSetting};
use overcoil_protocol::decisions::{
    ADMISSION_FORECAST, AdmissionDecision, CLIENT_PENDING, DECISION_ADMIT, DECISION_ANSWER_WAIT,
    DECISION_ARCHIVE_COMMAND, DECISION_ARTIFACT, DECISION_CHALLENGE, DECISION_CHECK_FOR_UPDATE,
    DECISION_COMMAND_SETTINGS, DECISION_CONFIRM_RUN, DECISION_DECLINE_REQUEST,
    DECISION_DISABLE_COMMAND, DECISION_DISMISS_OFFER, DECISION_DRAIN, DECISION_ENROLL_CLIENT,
    DECISION_GRANT_CAPABILITY, DECISION_PROFILE_DELETE, DECISION_PROFILE_SAVE, DECISION_RECOVER,
    DECISION_REGISTER_ROOT, DECISION_REJECT, DECISION_REJECT_CLIENT, DECISION_REMOVE_ROOT,
    DECISION_REQUEST_NOTIFICATIONS, DECISION_RESTORE_COMMAND, DECISION_RETENTION,
    DECISION_REVOKE_ADMISSION, DECISION_REVOKE_CLIENT, DECISION_SCHEDULE, DECISION_SECRET_ADD,
    DECISION_SECRET_IMPORT, DECISION_SECRET_REMOVE, DECISION_SECRET_SET, DECISION_SET_BUTTONS,
    DECISION_SET_SCHEDULE_TIMING, DECISION_SETTINGS, DECISION_SETUP, DECISION_SHARE_REPAIR_PACKAGE,
    DECISION_SKIP_CLEANUP, DECISION_STATE_RESET, DECISION_TAKE_OFFER, DECISION_UNDRAIN,
    DECISION_VERIFY_PROPOSAL, DECISION_WITHDRAW_CAPABILITY, DECISION_WRITE_REPAIR_FILE,
    DecisionAdmitParams, DecisionAdmitResult, DecisionChallengeParams, DecisionChallengeResult,
    DecisionDrainParams, DecisionDrainResult, DecisionProfileDeleteParams, DecisionProfileResult,
    DecisionProfileSaveParams, DecisionRecoverParams, DecisionRecoverResult, DecisionRejectParams,
    DecisionRejectResult, DecisionUndrainParams, DecisionUndrainResult, EnrollmentDecision,
    MAX_NOTE_BYTES, PENDING_READS, ProfileDeleteDecision, ProfileSaveDecision, REQUEST_PENDING,
    RUN_PENDING, Readmission, Readmitted, RecoveryDecision, SETTINGS_PENDING, SETTINGS_SET,
    ScheduleChoice, UPDATE_STATUS, UpdateStatusParams,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    CatalogueState, ClientRequestKind, RunPolicy, Source, VerificationStatus,
};
use overcoil_protocol::presence::PresenceAssertion;
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceChallenge};
use overcoil_store::chain::{ChainRecord, ChallengeRow, Integrity, ProfileWrite, StoreError};
use overcoil_store::flows;
use overcoil_store::instant::to_time;
use overcoil_store::invocation::Scope;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ExamplesBasis, ExamplesStatus, Payload, PayloadKind, Policy, ProfileDefinition,
    ProfileDeletion, ProfileUse, SecretGrant, Target,
};
use overcoil_store::profiles::ProfileRow;
use overcoil_store::reviews::ReviewNote;
use overcoil_store::schedules::ScheduleWrite;
use overcoil_store::verifications::VerificationRecordRow;

use crate::base64;
use crate::catalogue;
use crate::chain::ChainView;
use crate::composite::carry::Appended;
use crate::composite::decide::{self, Deciding, Group};
use crate::confirmations;
use crate::enrollment;
use crate::error;
use crate::gates;
use crate::lifecycle;
use crate::ops::parse_params;
use crate::platform;
use crate::presence::{self, IssuedChallenge, PresenceVerifier, Refusal};
use crate::profiles;
use crate::readmission;
use crate::secrets;
use crate::server::Shared;
use overcoil_catalogue::{Catalogue, Composition, Entry};
use overcoil_format::{Document, v2};
use overcoil_protocol::presence::PresenceDecision;

const POLICIES_JSON: &str = include_str!("../../../spec/policy/policies.json");

/// `policies.json`, parsed once; null when the embedded registry doesn't parse, so every reader
/// finds nothing and fails closed.
fn policies_registry() -> &'static Value {
    static REGISTRY: OnceLock<Value> = OnceLock::new();
    REGISTRY.get_or_init(|| serde_json::from_str(POLICIES_JSON).unwrap_or(Value::Null))
}

pub(crate) fn invalid(field: &str, message: &str) -> Box<ProtocolError> {
    error::error("invalid_params", message, Some(field), json!({}))
}

pub(crate) fn internal(detail: String) -> Box<ProtocolError> {
    error::error(
        "internal_error",
        "The runtime could not complete the decision.",
        None,
        json!({"incident": detail}),
    )
}

pub(crate) fn store_error(error: StoreError) -> Box<ProtocolError> {
    match error {
        StoreError::Lockdown(lockdown) => gates::integrity(Integrity::Lockdown(lockdown))
            .err()
            .unwrap_or_else(|| internal("a lockdown that the integrity gate passed".to_owned())),
        StoreError::NotInLockdown => error::simple(
            "not_in_lockdown",
            "Overcoil is not in integrity lockdown, so there is nothing to recover from.",
        ),
        StoreError::ChallengeUnavailable { used } => presence_refused(if used {
            Refusal::Used
        } else {
            Refusal::UnknownChallenge
        }),
        StoreError::RequestNotPending { .. } => crate::requests::not_pending(),
        other => internal(other.to_string()),
    }
}

fn presence_refused(refusal: Refusal) -> Box<ProtocolError> {
    match refusal {
        Refusal::Malformed => invalid(
            "/params/presence",
            "The presence assertion doesn\u{2019}t have the assertion\u{2019}s shape.",
        ),
        reason => error::error(
            "presence_required",
            "The decision needs a human-presence assertion that binds it.",
            None,
            json!({"reason": reason.reason()}),
        ),
    }
}

/// The one catalogue entry with the ID, valid and unique.
fn entry_by_id<'a>(
    catalogue: &'a Catalogue,
    command_id: &str,
    field: &str,
) -> Result<&'a Entry, Box<ProtocolError>> {
    let entries = catalogue.by_id(command_id);
    match entries.as_slice() {
        [] => Err(error::error(
            "command_not_found",
            format!("No command has the ID {command_id}."),
            Some(field),
            json!({"reference": command_id}),
        )),
        [entry] => Ok(entry),
        several => Err(error::error(
            "identity_conflict",
            "Two files claim the command\u{2019}s ID.",
            Some(field),
            json!({"sources": several.iter().map(|e| json!({"root": e.root.name, "path": e.path})).collect::<Vec<_>>()}),
        )),
    }
}

/// The record and rows a preset's first grant writes.
type FirstGrant = (Payload, ProfileWrite);

/// What an admission decision appends: the admission, the one it supersedes, and the record and
/// rows of each preset it grants for the first time.
pub(crate) struct Built {
    pub(crate) admission: Admission,
    first_grants: Vec<FirstGrant>,
    /// The flow, when the command is one.
    pub(crate) flow: Option<v2::Command>,
}

/// The profiles an admission grants, and the presets it stores for the first time.
struct Granted {
    used: Vec<ProfileUse>,
    first_grants: Vec<FirstGrant>,
}

/// The profiles a decision grants, checked against the file and the stored profiles: the names
/// the file lists in its order, each at the revision it resolves to now.
fn granted_profiles(
    at: &str,
    listed: &[String],
    decision: &[Map<String, Value>],
    rows: &[ProfileRow],
    records: &[ChainRecord],
) -> Result<Granted, Box<ProtocolError>> {
    let used: Vec<ProfileUse> = decision
        .iter()
        .map(|p| serde_json::from_value(Value::Object(p.clone())))
        .collect::<Result<_, _>>()
        .map_err(|_| {
            invalid(
                &format!("{at}/profiles"),
                "A profile use is a name and a revision.",
            )
        })?;
    if used
        .iter()
        .map(|p| p.name.as_str())
        .ne(listed.iter().map(String::as_str))
    {
        return Err(invalid(
            &format!("{at}/profiles"),
            "The profiles are the ones the file lists, in its order.",
        ));
    }
    let chain = ChainView::new(records);
    let mut first_grants = Vec::new();
    for (index, used) in used.iter().enumerate() {
        let field = format!("{at}/profiles/{index}");
        let resolved = profiles::resolve(&used.name, rows, &chain)
            .map_err(internal)?
            .ok_or_else(|| {
                error::error(
                    "not_found",
                    format!("No profile or preset is named {}.", used.name),
                    Some(&field),
                    json!({"resource": "profile"}),
                )
            })?;
        if resolved.revision != used.revision {
            return Err(error::error(
                "revision_conflict",
                format!(
                    "The profile {} is at revision {}, not the one the decision names.",
                    used.name, resolved.revision
                ),
                Some(&field),
                json!({"current_revision": resolved.revision.to_string()}),
            ));
        }
        if let Some(first) = resolved.first_grant() {
            first_grants.push(first);
        }
    }
    Ok(Granted { used, first_grants })
}

/// What the runtime read of a command's saved examples for an admission: the examples revision
/// of its folder, and its verification records, newest first.
pub(crate) struct ExamplesSeen {
    revision: Option<String>,
    verifications: Vec<VerificationRecordRow>,
}

impl ExamplesSeen {
    /// The examples revision of every command named, by command ID, read under the writer lock
    /// so a write's staging folder is never part of it: a version 1 command's file, or a flow's.
    /// The verification records are read later, in the store's closure.
    pub(crate) async fn revisions<'a>(
        shared: &Shared,
        ids: impl Iterator<Item = &'a str>,
    ) -> BTreeMap<String, Option<String>> {
        let catalogue = shared.catalogue();
        let reach = shared.reach();
        let _writer = shared.writer.lock().await;
        ids.map(|id| {
            let revision = catalogue
                .by_id(id)
                .into_iter()
                .next()
                .and_then(|entry| catalogue::examples_revision(entry, &reach));
            (id.to_owned(), revision)
        })
        .collect()
    }

    /// Every command a decision names: its own, each child a flow's approval approves with it,
    /// and each flow it re-acknowledges.
    fn named(decision: &AdmissionDecision) -> Vec<&str> {
        let mut named = vec![decision.command_id.as_str()];
        named.extend(
            decision
                .approve_children
                .iter()
                .map(|child| child.command_id.as_str()),
        );
        named.extend(
            decision
                .reacknowledge
                .iter()
                .map(|flow| flow.command_id.as_str()),
        );
        named
    }

    pub(crate) fn read(
        store: &Store,
        command_id: &str,
        revision: Option<String>,
    ) -> Result<Self, Box<ProtocolError>> {
        let verifications = match revision {
            Some(_) => store.verifications_of(command_id).map_err(store_error)?,
            None => Vec::new(),
        };
        Ok(Self {
            revision,
            verifications,
        })
    }
}

/// The safety key that decides whether approving over failing examples needs the person's
/// explicit override.
pub const FAILING_EXAMPLES_NEED_OVERRIDE: &str = "approval.failing_examples_need_override";

/// Whether approving `command_id` over saved examples that failed needs the person's explicit
/// override: `approval.failing_examples_need_override` in force for the command on the chain
/// `records`, its strictest value when the chain can't answer.
pub(crate) fn override_needed(records: &[ChainRecord], command_id: &str) -> bool {
    crate::settings_file::safety::in_force_bool(
        records,
        FAILING_EXAMPLES_NEED_OVERRIDE,
        &crate::settings_file::resolve::Context {
            command: Some(command_id),
            ..Default::default()
        },
    )
    .unwrap_or(true)
}

/// The record of the examples an admission was decided against (`spec/policy/decisions.md`,
/// `decision.admit`): the status `example.list` reports for the digest being admitted and the
/// current examples revision. A failed status is refused `examples_failing` unless the person
/// overrode it or, with `override_needed` false, the approval keys in force let it pass without
/// one ([`override_needed`]); an override of anything else is refused as invalid. No gate reads
/// it.
pub(crate) fn examples_basis(
    at: &str,
    catalogue: &Catalogue,
    executable_digest: &str,
    seen: &ExamplesSeen,
    overridden: bool,
    override_needed: bool,
) -> Result<Option<Box<ExamplesBasis>>, Box<ProtocolError>> {
    let Some(held) = examples_held(catalogue, executable_digest, seen) else {
        if overridden {
            return Err(invalid(
                &format!("{at}/examples_override"),
                "The command has no saved examples to override.",
            ));
        }
        return Ok(None);
    };
    let ExamplesBasis {
        examples_revision: revision,
        status,
        verification_id,
        ..
    } = held;
    match (status, overridden) {
        (ExamplesStatus::Failed, false) if override_needed => Err(error::error(
            "examples_failing",
            "The command\u{2019}s saved examples failed their verification for this revision.",
            Some(&format!("{at}/examples_override")),
            json!({"examples_revision": revision, "verification_id": verification_id}),
        )),
        (ExamplesStatus::Passed | ExamplesStatus::Unverified, true) => Err(invalid(
            &format!("{at}/examples_override"),
            "Only examples that failed their verification are overridden.",
        )),
        _ => Ok(Some(Box::new(ExamplesBasis {
            examples_revision: revision,
            status,
            verification_id,
            overridden,
        }))),
    }
}

/// The status the runtime holds for an executable digest and the command's current examples
/// revision, as `example.list` reports it, with the verification that decided it and no
/// override; none when the command has no saved examples.
pub(crate) fn examples_held(
    catalogue: &Catalogue,
    executable_digest: &str,
    seen: &ExamplesSeen,
) -> Option<ExamplesBasis> {
    let revision = seen.revision.as_ref()?;
    let (status, verification_id) = crate::verification::current_status(
        catalogue,
        &seen.verifications,
        executable_digest,
        revision,
    );
    let status = match status {
        VerificationStatus::Passed => ExamplesStatus::Passed,
        VerificationStatus::Failed => ExamplesStatus::Failed,
        VerificationStatus::Unverified => ExamplesStatus::Unverified,
    };
    Some(ExamplesBasis {
        examples_revision: revision.clone(),
        status,
        verification_id,
        overridden: false,
    })
}

/// What an admission is decided for: the command's current file, as one catalogue snapshot holds
/// it, with what the file declares: a version 1 command's valid catalogue entry, or a version 2
/// work command's, service's or flow's.
struct Subject<'a> {
    entry: &'a Entry,
    /// The file's run setting in force: its `run`, or the default its `risk` gives.
    run_setting: RunSetting,
    /// The declared parameters' names.
    params: Vec<String>,
    /// The profiles the file lists, in its order.
    profiles: Vec<String>,
    /// The file's secret references, each as the slot and the variable it fills, in the order
    /// of the variables (`spec/policy/approval.md`, saved secrets).
    secret_references: Vec<SecretGrant>,
    /// The buttons the file lists, which the admission records (`spec/policy/approval.md`,
    /// buttons).
    buttons: Vec<Button>,
    executable_digest: String,
    schema_digest: String,
    full_file_revision: String,
    flow: Option<&'a v2::Command>,
}

/// The command a decision names, valid and unique, as [`Subject`] reads it.
fn subject<'a>(
    catalogue: &'a Catalogue,
    command_id: &str,
    at: &str,
) -> Result<Subject<'a>, Box<ProtocolError>> {
    let field = format!("{at}/command_id");
    let invalid_command = || {
        error::error(
            "command_invalid",
            "The command\u{2019}s current source fails validation, so it cannot be admitted.",
            Some(&field),
            json!({}),
        )
    };
    let entry = entry_by_id(catalogue, command_id, &field)?;
    if entry.state == CatalogueState::Valid
        && let Some(command) = entry.version_2.as_deref()
    {
        let document = Document::V2(Box::new(command.clone()));
        let is_flow = command.kind == v2::Kind::Flow;
        // A work command's approval binds what its file declares, version 2's digests included,
        // as a version 1 command's does; a flow lists no profiles.
        return Ok(Subject {
            entry,
            run_setting: command.frontmatter.run_setting(),
            params: entry
                .params()
                .iter()
                .map(|param| param.name().to_owned())
                .collect(),
            profiles: if is_flow {
                Vec::new()
            } else {
                command.frontmatter.profiles.clone().unwrap_or_default()
            },
            secret_references: secret_references(command.frontmatter.env.as_ref()),
            buttons: command.frontmatter.buttons(),
            executable_digest: document.executable_digest(),
            schema_digest: document.schema_digest(),
            full_file_revision: overcoil_format::full_file_revision(&entry.bytes),
            flow: is_flow.then_some(command),
        });
    }
    let command = match (entry.state, &entry.command) {
        (CatalogueState::Valid, Some(command)) => command,
        _ => return Err(invalid_command()),
    };
    let (Some(executable_digest), Some(schema_digest), Some(full_file_revision)) = (
        &entry.executable_digest,
        &entry.schema_digest,
        &entry.full_file_revision,
    ) else {
        return Err(error::error(
            "command_invalid",
            "The command has no digests to admit.",
            Some(&field),
            json!({}),
        ));
    };
    Ok(Subject {
        entry,
        run_setting: command.frontmatter.run_setting(),
        params: command
            .frontmatter
            .params
            .iter()
            .flatten()
            .map(|param| param.name().to_owned())
            .collect(),
        profiles: command.frontmatter.profiles.clone().unwrap_or_default(),
        secret_references: secret_references(command.frontmatter.env.as_ref()),
        buttons: command.frontmatter.buttons(),
        executable_digest: executable_digest.clone(),
        schema_digest: schema_digest.clone(),
        full_file_revision: full_file_revision.clone(),
        flow: None,
    })
}

/// The secret references of a file's `env`, each as the slot and the variable it fills, in the
/// order of the variables: what a new approval grants, and nothing else.
fn secret_references(env: Option<&BTreeMap<String, EnvValue>>) -> Vec<SecretGrant> {
    env.into_iter()
        .flatten()
        .filter_map(|(variable, value)| match value {
            EnvValue::Secret(reference) => Some(SecretGrant {
                slot: reference.secret.clone(),
                variable: variable.clone(),
            }),
            EnvValue::Literal(_) => None,
        })
        .collect()
}

/// What an admission decision's policy member must say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PolicyRule {
    /// The file's run setting, as `policies.json` records it: every new approval.
    RunSetting,
    /// The prior approval it repeats, whatever its policy: a command
    /// re-approved together with others after a re-trust, which carries its approval over
    /// (`spec/policy/decisions.md`, re-approving unchanged commands together).
    PriorApproval,
}

/// The admission payload a decision produces for the command's current state, the approval in
/// force, and the presets it stores: every rule of `decision.admit` but its reconnections,
/// presence and a flow's own rules. A flow's admission comes back without its `flow` member,
/// which [`crate::composite::decide::plan_flow`] builds. `examples` is none for a forecast,
/// which leaves the examples to the decision.
pub(crate) fn build_admission(
    at: &str,
    catalogue: &Catalogue,
    decision: &AdmissionDecision,
    records: &[ChainRecord],
    rows: &[ProfileRow],
    examples: Option<&ExamplesSeen>,
    rule: PolicyRule,
) -> Result<Built, Box<ProtocolError>> {
    let subject = subject(catalogue, &decision.command_id, at)?;
    if subject.flow.is_none() {
        for (member, present) in [
            ("children", decision.children.is_some()),
            ("step_grants", decision.step_grants.is_some()),
            ("approve_children", !decision.approve_children.is_empty()),
        ] {
            if present {
                return Err(invalid(
                    &format!("{at}/{member}"),
                    "Only a flow\u{2019}s approval carries this member.",
                ));
            }
        }
    }
    let entry = subject.entry;
    if subject.executable_digest != decision.executable_digest
        || subject.schema_digest != decision.schema_digest
    {
        return Err(error::error(
            "revision_conflict",
            "The decision names digests that are not the file\u{2019}s current ones.",
            Some(&format!("{at}/executable_digest")),
            json!({"current_revision": subject.full_file_revision}),
        ));
    }
    let examples = match examples {
        Some(seen) => examples_basis(
            at,
            catalogue,
            &subject.executable_digest,
            seen,
            decision.examples_override,
            override_needed(records, &decision.command_id),
        )?,
        None => None,
    };
    let policy = match decision.policy {
        RunPolicy::Confirm => Policy::Confirm,
        RunPolicy::AllowScoped => Policy::AllowScoped,
        RunPolicy::ConfirmTarget => Policy::ConfirmTarget,
    };
    let scope: Option<Scope> = match (&decision.scope, policy) {
        (Some(scope), Policy::AllowScoped) => Some(
            serde_json::from_value(Value::Object(scope.clone())).map_err(|_| {
                invalid(
                    &format!("{at}/scope"),
                    "The scope isn\u{2019}t one of the two kinds.",
                )
            })?,
        ),
        (None, Policy::AllowScoped) => {
            return Err(invalid(
                &format!("{at}/scope"),
                "allow_scoped needs a scope.",
            ));
        }
        (Some(_), _) => {
            return Err(invalid(
                &format!("{at}/scope"),
                "Only allow_scoped carries a scope.",
            ));
        }
        (None, _) => None,
    };
    let target: Option<Target> = match (&decision.target, policy) {
        (Some(target), Policy::ConfirmTarget) => {
            let target: Target =
                serde_json::from_value(Value::Object(target.clone())).map_err(|_| {
                    invalid(
                        &format!("{at}/target"),
                        "The target isn\u{2019}t one of the two kinds.",
                    )
                })?;
            if let Target::Inputs { params } = &target
                && (params.is_empty() || params.iter().any(|name| !subject.params.contains(name)))
            {
                return Err(invalid(
                    &format!("{at}/target/params"),
                    "A target names declared parameters.",
                ));
            }
            Some(target)
        }
        (Some(_), _) => {
            return Err(invalid(
                &format!("{at}/target"),
                "Only confirm_target carries a target.",
            ));
        }
        (None, _) => None,
    };
    if rule == PolicyRule::RunSetting {
        records_run_setting(
            at,
            subject.run_setting,
            policy,
            scope.as_ref(),
            target.is_some(),
        )?;
    }
    let Granted {
        used: profiles,
        first_grants,
    } = granted_profiles(at, &subject.profiles, &decision.profiles, rows, records)?;
    let secret_grants: Vec<SecretGrant> = decision
        .secret_grants
        .iter()
        .map(|g| serde_json::from_value(Value::Object(g.clone())))
        .collect::<Result<_, _>>()
        .map_err(|_| {
            invalid(
                &format!("{at}/secret_grants"),
                "A grant is a slot and a variable.",
            )
        })?;
    // A flow runs no process, so its approval grants no secret (`spec/policy/flows.md`).
    if subject.flow.is_some() && !secret_grants.is_empty() {
        return Err(invalid(
            &format!("{at}/secret_grants"),
            "A flow\u{2019}s approval grants no secret.",
        ));
    }
    // One tap grants exactly the saved secrets the file names, whether or not a value is saved
    // under each yet: the person neither adds nor removes one (`spec/policy/approval.md`).
    if rule == PolicyRule::RunSetting && secret_grants != subject.secret_references {
        return Err(invalid(
            &format!("{at}/secret_grants"),
            "An approval grants exactly the secrets the file names, each to the variable it fills, in the order of the variables.",
        ));
    }
    // The generation counts every admission, revoked or not.
    let generation = ChainView::new(records)
        .admission(&decision.command_id)
        .map_or(1, |c| c.payload.generation + 1);
    let admission = Admission {
        buttons: Admission::buttons_of(subject.buttons.clone()),
        command_id: decision.command_id.clone(),
        executable_digest: subject.executable_digest.clone(),
        full_file_revision: subject.full_file_revision.clone(),
        generation,
        policy,
        profiles,
        root: entry.root.root_id.clone(),
        schema_digest: subject.schema_digest.clone(),
        scope,
        secret_grants,
        source: Source {
            root: entry.root.name.clone(),
            path: entry.path.clone(),
        },
        target,
        examples,
        flow: None,
    };
    Ok(Built {
        admission,
        first_grants,
        flow: subject.flow.cloned(),
    })
}

/// The admission a flow's tap gives a child that needs no approval (`spec/policy/flows.md`,
/// children approved with the flow): its current file, the policy its run setting records, the
/// profiles and secret grants its file names, at its next generation, with no examples, which the
/// decision records. Every rule of `decision.admit` that `build_admission` checks holds for it.
/// A preset it names for the first time is stored as the decision commits.
pub(crate) fn child_admission(
    at: &str,
    catalogue: &Catalogue,
    command_id: &str,
    records: &[ChainRecord],
    rows: &[ProfileRow],
) -> Result<Admission, Box<ProtocolError>> {
    let subject = subject(catalogue, command_id, at)?;
    let (policy, scope) = recorded_policy(subject.run_setting).ok_or_else(|| {
        internal(format!(
            "policies.json records no policy for the run setting {}",
            subject.run_setting
        ))
    })?;
    let chain = ChainView::new(records);
    let profiles = subject
        .profiles
        .iter()
        .map(|name| {
            // A name that resolves to nothing is refused as the grant is checked.
            let revision = profiles::resolve(name, rows, &chain)
                .map_err(internal)?
                .map_or(1, |resolved| resolved.revision);
            to_map(&ProfileUse {
                name: name.clone(),
                revision,
            })
        })
        .collect::<Result<_, _>>()?;
    let decision = AdmissionDecision {
        command_id: command_id.to_owned(),
        executable_digest: subject.executable_digest.clone(),
        schema_digest: subject.schema_digest.clone(),
        policy: match policy {
            Policy::Confirm => RunPolicy::Confirm,
            Policy::AllowScoped => RunPolicy::AllowScoped,
            Policy::ConfirmTarget => RunPolicy::ConfirmTarget,
        },
        scope: scope.as_ref().map(to_map).transpose()?,
        target: None,
        profiles,
        secret_grants: subject
            .secret_references
            .iter()
            .map(to_map)
            .collect::<Result<_, _>>()?,
        examples_override: false,
        children: None,
        step_grants: None,
        approve_children: Vec::new(),
        reacknowledge: Vec::new(),
    };
    build_admission(
        at,
        catalogue,
        &decision,
        records,
        rows,
        None,
        PolicyRule::RunSetting,
    )
    .map(|built| built.admission)
}

/// The record and rows of each preset an admission is the first to grant.
fn first_grants_of(
    admission: &Admission,
    records: &[ChainRecord],
    rows: &[ProfileRow],
) -> Result<Vec<FirstGrant>, Box<ProtocolError>> {
    let chain = ChainView::new(records);
    let mut grants = Vec::new();
    for used in &admission.profiles {
        grants.extend(
            profiles::resolve(&used.name, rows, &chain)
                .map_err(internal)?
                .and_then(|resolved| resolved.first_grant()),
        );
    }
    Ok(grants)
}

/// The policy and scope a new admission records for a run setting (`spec/policy/policies.json`,
/// `run_settings`): `automatic` as `allow_scoped` with an `any_valid` scope, `touch_id` as
/// `confirm` with none. None when the embedded registry lacks the setting, which fails closed.
pub(crate) fn recorded_policy(setting: RunSetting) -> Option<(Policy, Option<Scope>)> {
    let row = policies_registry()
        .get("run_settings")?
        .as_array()?
        .iter()
        .find(|row| row.get("run").and_then(Value::as_str) == Some(setting.as_str()))?;
    let policy = row.get("policy").and_then(Value::as_str)?;
    let policy = Policy::ALL.iter().copied().find(|p| p.as_str() == policy)?;
    let scope = match row.get("scope")? {
        Value::Null => None,
        Value::String(kind) if kind == "any_valid" => Some(Scope::AnyValid),
        _ => return None,
    };
    Some((policy, scope))
}

/// Refuses a decision whose policy, scope or target isn't what the file's run setting records:
/// the person chooses none of them (`spec/policy/approval.md`, what an approval covers).
fn records_run_setting(
    at: &str,
    setting: RunSetting,
    policy: Policy,
    scope: Option<&Scope>,
    has_target: bool,
) -> Result<(), Box<ProtocolError>> {
    let Some((recorded, recorded_scope)) = recorded_policy(setting) else {
        return Err(internal(format!(
            "policies.json records no policy for the run setting {setting}"
        )));
    };
    let words = "An approval records the file\u{2019}s run setting: `automatic` as allow_scoped with an any_valid scope, `touch_id` as confirm.";
    if policy != recorded {
        return Err(invalid(&format!("{at}/policy"), words));
    }
    if scope != recorded_scope.as_ref() {
        return Err(invalid(&format!("{at}/scope"), words));
    }
    if has_target {
        return Err(invalid(&format!("{at}/target"), words));
    }
    Ok(())
}

pub(crate) fn to_map<T: serde::Serialize>(
    value: &T,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(internal("serialize".to_owned())),
    }
}

/// Serves one human decision by operation name. In lockdown every decision is refused with
/// `integrity_lockdown` before its parameters are read, and nothing is appended or answered;
/// `run.pending`, `client.pending` and `request.pending` still read what is waiting, and a recovery and its
/// challenge are served. The append verifies the chain again inside its own transaction, so a
/// lockdown it finds refuses the decision the same way.
pub async fn handle(
    shared: &Arc<Shared>,
    op: &str,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let recovering =
        op == DECISION_RECOVER || (op == DECISION_CHALLENGE && params.contains_key("recover"));
    // Draining decides nothing about policy, so an uninstall in lockdown can still drain; a line
    // of the settings file is outside the chain, which anyone may edit, so it is written too.
    if !PENDING_READS.contains(&op)
        && !recovering
        && op != DECISION_DRAIN
        && op != DECISION_UNDRAIN
        && op != SETTINGS_SET
    {
        let integrity = shared
            .with_store(|store| store.integrity())
            .await
            .map_err(internal)?;
        gates::integrity(integrity)?;
    }
    // A decision the settings file mirrors is written back into its line once it is made
    // (`spec/storage/settings-file.md`, writes): what moved is told apart by the values in force
    // before and after it.
    let before = if WRITTEN_BACK.contains(&op) {
        crate::settings_file::write_back::in_force(shared).await
    } else {
        None
    };
    let answer = match op {
        DECISION_CHALLENGE => challenge(shared, params).await,
        DECISION_ADMIT => admit(shared, params).await,
        DECISION_REJECT => reject(shared, params).await,
        DECISION_PROFILE_SAVE => profile_save(shared, params).await,
        DECISION_PROFILE_DELETE => profile_delete(shared, params).await,
        DECISION_CONFIRM_RUN => confirmations::confirm_run(shared, params).await,
        DECISION_RECOVER => recover(shared, params).await,
        RUN_PENDING => confirmations::pending(shared, params).await,
        DECISION_ENROLL_CLIENT => enrollment::enroll(shared, params).await,
        DECISION_REJECT_CLIENT => enrollment::reject(shared, params).await,
        DECISION_REVOKE_CLIENT => enrollment::revoke(shared, params).await,
        DECISION_GRANT_CAPABILITY => crate::grants::grant(shared, params).await,
        DECISION_WITHDRAW_CAPABILITY => crate::grants::withdraw(shared, params).await,
        CLIENT_PENDING => enrollment::pending(shared, params).await,
        REQUEST_PENDING => crate::requests::pending(shared, params).await,
        DECISION_DECLINE_REQUEST => crate::requests::decline(shared, params).await,
        SETTINGS_PENDING => crate::settings_file::safety::pending(shared, params).await,
        DECISION_SETTINGS => crate::settings_file::safety::decide(shared, params).await,
        DECISION_DISABLE_COMMAND => lifecycle::disable(shared, params).await,
        DECISION_COMMAND_SETTINGS => lifecycle::settings(shared, params).await,
        DECISION_REVOKE_ADMISSION => lifecycle::revoke(shared, params).await,
        DECISION_ARCHIVE_COMMAND => lifecycle::archive(shared, params).await,
        DECISION_RESTORE_COMMAND => lifecycle::restore(shared, params).await,
        DECISION_SET_BUTTONS => crate::buttons::set_buttons(shared, params).await,
        DECISION_SET_SCHEDULE_TIMING => {
            crate::schedule_timing::set_schedule_timing(shared, params).await
        }
        DECISION_SECRET_SET => secrets::set(shared, params).await,
        DECISION_SECRET_REMOVE => secrets::remove(shared, params).await,
        DECISION_SECRET_IMPORT => crate::imports::decide(shared, params).await,
        DECISION_SECRET_ADD => crate::typed::decide(shared, params).await,
        DECISION_SHARE_REPAIR_PACKAGE => crate::repair::share(shared, params).await,
        DECISION_WRITE_REPAIR_FILE => crate::repair::write_file(shared, params).await,
        DECISION_SCHEDULE => crate::scheduler::decide(shared, params).await,
        DECISION_RETENTION => crate::keeping::retention(shared, params).await,
        DECISION_ARTIFACT => crate::keeping::artifact(shared, params).await,
        DECISION_STATE_RESET => crate::keeping::state_reset(shared, params).await,
        DECISION_VERIFY_PROPOSAL => crate::verification::verify_proposal(shared, params).await,
        DECISION_DRAIN => drain(shared, params).await,
        DECISION_UNDRAIN => undrain(shared, params),
        UPDATE_STATUS => update_status(shared, params).await,
        DECISION_CHECK_FOR_UPDATE => crate::updater::check_for_update(shared, params).await,
        DECISION_REGISTER_ROOT => crate::roots::register(shared, params).await,
        DECISION_REMOVE_ROOT => crate::roots::remove(shared, params).await,
        DECISION_SETUP => crate::setup::decide(shared, params).await,
        DECISION_REQUEST_NOTIFICATIONS => crate::roots::request_notifications(shared, params).await,
        DECISION_SKIP_CLEANUP => crate::flows::cleanup::skip_cleanup(shared, params).await,
        DECISION_ANSWER_WAIT => crate::flows::person::answer_wait(shared, params).await,
        DECISION_TAKE_OFFER => crate::flows::person::take_offer(shared, params).await,
        DECISION_DISMISS_OFFER => crate::flows::person::dismiss_offer(shared, params).await,
        ADMISSION_FORECAST => crate::composite::forecast::serve(shared, params).await,
        SETTINGS_SET => crate::settings_file::serve_set(shared, params).await,
        other => Err(error::error(
            "unknown_operation",
            format!("{other} is not a human decision this runtime serves."),
            Some("/op"),
            json!({"op": other}),
        )),
    };
    // A decision may change a schedule's standing: its own state, or the approval a schedule's
    // enablement names.
    if answer.is_ok()
        && op != DECISION_CHALLENGE
        && op != ADMISSION_FORECAST
        && op != SETTINGS_SET
        && !PENDING_READS.contains(&op)
    {
        shared.schedules_changed();
        shared.needs_you_changed();
        shared.updater.nudge();
    }
    if answer.is_ok() {
        crate::settings_file::write_back::after_decision(shared, before).await;
    }
    answer
}

/// The decisions whose outcome a settings key states: a folder registered or removed, setup's
/// folder and connections, a client connected or disconnected, a capability granted or withdrawn, retention, and a settings page
/// approved. A recovery is not one: after a reset every line is read as new.
const WRITTEN_BACK: [&str; 9] = [
    DECISION_REGISTER_ROOT,
    DECISION_SETUP,
    DECISION_REMOVE_ROOT,
    DECISION_ENROLL_CLIENT,
    DECISION_REVOKE_CLIENT,
    DECISION_GRANT_CAPABILITY,
    DECISION_WITHDRAW_CAPABILITY,
    DECISION_RETENTION,
    DECISION_SETTINGS,
];

/// `decision.drain`: stops the runtime taking runs, for an uninstall or update, and answers
/// since when and what it still holds. Draining again answers the first time; nothing undoes it
/// but the runtime stopping.
async fn drain(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let _: DecisionDrainParams = parse_params(params)?;
    let held = Arc::clone(shared);
    // Set with the store held, which every dispatch transaction holds while it reads it, so each
    // run either passed its boundary before the drain, and is counted running here, or stays
    // queued; read in the same hold, so no run counted running passed its boundary after the
    // instant the drain answers. A service's run takes no place in the running limit, but the
    // drain lets it go on as any run past its boundary, so it counts among those still running.
    let (since, running, queued) = shared
        .with_store(move |store| {
            let since = held.drain(held.now_ms());
            // A drained runtime keeps nothing awake, whatever still runs.
            held.keep_awake.end();
            let (running, queued) = store.run_counts()?;
            Ok::<_, overcoil_store::chain::StoreError>((
                since,
                running + store.serving_count()?,
                queued,
            ))
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    to_map(&DecisionDrainResult {
        draining_since: to_time(since),
        running,
        queued,
    })
}

/// `decision.undrain`: ends a drain an update made when it changed nothing, so the runtime takes
/// runs again; refused once the runtime has begun to stop (`spec/policy/decisions.md`).
fn undrain(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let _: DecisionUndrainParams = parse_params(params)?;
    if shared
        .shutting_down
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err(error::simple(
            "shutting_down",
            "The runtime is shutting down.",
        ));
    }
    to_map(&DecisionUndrainResult {
        draining: shared.undrain(),
    })
}

/// `update.status`: what the updater left for the app (`spec/scheduling/auto-update.md`).
async fn update_status(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let _: UpdateStatusParams = parse_params(params)?;
    let auto_update = crate::updater::auto_update_in_force(shared).await;
    to_map(
        &shared
            .updater
            .status(auto_update, &shared.clock.time_zone(), shared.now_ms()),
    )
}

/// Ends the confirmations a decision just made unusable, while the store is still held, so no
/// dispatch comes between the append and the invalidation. The decision is already committed, so
/// a failure here is reported and left to the executor's next tick.
pub(crate) fn invalidate_after(shared: &Shared, store: &mut Store, now: i64) {
    if let Err(error) = confirmations::settle(shared, store, now) {
        eprintln!(
            "overcoil-runtime: ending the confirmations a decision invalidated failed: {error}"
        );
        shared.log.failed(crate::runtime_log::Failure::Housekeeping(
            crate::runtime_log::Housekeeping::InvalidatedConfirmations,
        ));
    }
}

/// The decision a challenge names: exactly one of its members.
enum Named {
    /// An admission, with the further commands re-approved with it after a re-trust.
    Admission(AdmissionDecision, Vec<AdmissionDecision>),
    ProfileSave(ProfileSaveDecision),
    ProfileDelete(ProfileDeleteDecision),
    EnrollClient(EnrollmentDecision),
    Recovery(RecoveryDecision),
    Schedule(ScheduleChoice),
    RegisterRoot(overcoil_protocol::decisions::RootDecision),
    /// First-run setup's decision, which appends a record for each decision it holds.
    Setup(overcoil_protocol::decisions::SetupDecision),
    GrantCapability(overcoil_protocol::decisions::CapabilityDecision),
    Retention(overcoil_protocol::decisions::RetentionChoice),
    /// A secret decision, which appends no record: its member and the slot it names.
    Secret(&'static str, String),
    /// A secret import, which appends no record: the request and the decision it holds.
    SecretImport(overcoil_protocol::decisions::SecretImportChallenge),
    /// A typed value's save, which appends no record: the request and the slot it holds.
    SecretAdd(overcoil_protocol::decisions::SecretAddChallenge),
    ConfirmRun(overcoil_protocol::decisions::ConfirmRunChoice),
    DisableCommand(overcoil_protocol::decisions::DisableCommandDecision),
    /// A restore, which appends no record: the command it names.
    RestoreCommand(String),
    SetButtons(overcoil_protocol::decisions::SetButtonsDecision),
    SetScheduleTiming(overcoil_protocol::decisions::SetScheduleTimingDecision),
    /// A settings page's approval: the page it names.
    Settings(String),
    /// A decision only the settings file's `presence.also_ask_for` adds presence to, by the
    /// fingerprint of what it names.
    Asked(String),
}

impl Named {
    fn asked<T: serde::Serialize>(member: &str, named: &T) -> Self {
        Self::Asked(presence::asked_fingerprint(member, named))
    }

    fn from(params: DecisionChallengeParams) -> Result<Self, Box<ProtocolError>> {
        if !params.readmit.is_empty() && params.decision.is_none() {
            return Err(invalid(
                "/params/readmit",
                "Commands are re-approved together only beside an admission decision.",
            ));
        }
        let readmit = params.readmit;
        let named = [
            params
                .decision
                .map(|decision| Self::Admission(decision, readmit)),
            params.profile_save.map(Self::ProfileSave),
            params.profile_delete.map(Self::ProfileDelete),
            params.recover.map(Self::Recovery),
            params.enroll_client.map(Self::EnrollClient),
            params.schedule.map(Self::Schedule),
            params.register_root.map(Self::RegisterRoot),
            params.setup.map(Self::Setup),
            params.grant_capability.map(Self::GrantCapability),
            params.retention.map(Self::Retention),
            params
                .secret_set
                .map(|named| Self::Secret(secrets::SET_MEMBER, named.slot)),
            params
                .secret_remove
                .map(|named| Self::Secret(secrets::REMOVE_MEMBER, named.slot)),
            params.secret_import.map(Self::SecretImport),
            params.secret_add.map(Self::SecretAdd),
            params.confirm_run.map(Self::ConfirmRun),
            params.disable_command.map(Self::DisableCommand),
            params
                .restore_command
                .map(|named| Self::RestoreCommand(named.command_id)),
            params.set_buttons.map(Self::SetButtons),
            params.set_schedule_timing.map(Self::SetScheduleTiming),
            params.settings.map(|named| Self::Settings(named.page_id)),
            params
                .archive_command
                .map(|named| Self::asked("archive_command", &named)),
            params
                .revoke_client
                .map(|named| Self::asked("revoke_client", &named)),
            params
                .withdraw_capability
                .map(|named| Self::asked("withdraw_capability", &named)),
            params
                .remove_root
                .map(|named| Self::asked("remove_root", &named)),
            params
                .skip_cleanup
                .map(|named| Self::asked("skip_cleanup", &named)),
            params
                .answer_wait
                .map(|named| Self::asked("answer_wait", &named)),
            params
                .take_offer
                .map(|named| Self::asked("take_offer", &named)),
        ];
        let mut named = named.into_iter().flatten();
        match (named.next(), named.next()) {
            (Some(one), None) => Ok(one),
            _ => Err(invalid(
                "/params",
                "A challenge names one decision: decision, profile_save, profile_delete, recover, enroll_client, schedule, register_root, setup, grant_capability, retention, confirm_run, secret_set, secret_remove, secret_import, secret_add, disable_command, restore_command, set_buttons, set_schedule_timing, settings, archive_command, revoke_client, withdraw_capability, remove_root, skip_cleanup, answer_wait or take_offer.",
            )),
        }
    }
}

/// `decision.challenge`: the payload the decision would append now, its fingerprint, and a
/// challenge drawn for it with the lifetime `presence.md` fixes.
async fn challenge(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    crate::schedules::decided_kind(
        params
            .get("schedule")
            .and_then(|schedule| schedule.get("decision")),
        "/params/schedule/decision",
    )?;
    crate::schedule_timing::checked_timing(
        params.get("set_schedule_timing"),
        "/params/set_schedule_timing",
    )?;
    let named = Named::from(parse_params(params)?)?;
    if let Named::ConfirmRun(choice) = named {
        return confirm_run_challenge(shared, choice).await;
    }
    // A schedule's payload, the record its decision appends, is read with the scheduler held,
    // outside the store's closure.
    let scheduled = match &named {
        Named::Schedule(choice) => Some(crate::scheduler::challenge_payload(shared, choice).await?),
        _ => None,
    };
    if let Named::Retention(choice) = &named {
        crate::keeping::checked(shared, "retention", choice)?;
    }
    let examples_revisions = match &named {
        Named::Admission(decision, readmit) => {
            ExamplesSeen::revisions(
                shared,
                std::iter::once(decision)
                    .chain(readmit)
                    .flat_map(ExamplesSeen::named),
            )
            .await
        }
        _ => BTreeMap::new(),
    };
    let mut random = [0u8; 32];
    platform::random_bytes(&mut random).map_err(|e| internal(e.to_string()))?;
    let value = base64::encode_url(&random);
    let now = shared.now_ms();
    let named = match named {
        Named::Secret(member, slot) => {
            return secrets::challenge(shared, member, slot, value, now).await;
        }
        Named::SecretImport(named) => {
            return crate::imports::challenge(shared, named, value, now).await;
        }
        Named::SecretAdd(named) => {
            return crate::typed::challenge(shared, named, value, now).await;
        }
        Named::SetButtons(decision) => {
            return crate::buttons::challenge(shared, decision, value, now).await;
        }
        Named::SetScheduleTiming(decision) => {
            return crate::schedule_timing::challenge(shared, decision, value, now).await;
        }
        Named::RestoreCommand(command_id) => {
            return restore_challenge(shared, command_id, value, now).await;
        }
        Named::Settings(page_id) => {
            return crate::settings_file::safety::challenge(shared, page_id, value, now).await;
        }
        Named::Asked(fingerprint) => {
            return bare_challenge(shared, fingerprint, value, now).await;
        }
        Named::Setup(decision) => {
            return crate::setup::challenge(shared, decision, value, now).await;
        }
        named => named,
    };
    let owner = Arc::clone(shared);
    let issued = shared
        .with_store(move |store| {
            let records = store.records().map_err(store_error)?;
            let rows = store.profiles().map_err(store_error)?;
            let mut further: Vec<Planned> = Vec::new();
            let mut composite: Option<Planned> = None;
            // The capabilities granted apart an enrollment grants with it, appended after it.
            let mut granted: Vec<Payload> = Vec::new();
            let payload = match &named {
                Named::Admission(decision, readmit) => {
                    let step: Vec<&AdmissionDecision> =
                        std::iter::once(decision).chain(readmit).collect();
                    let mut planned = plan_step(
                        &owner,
                        store,
                        &records,
                        &rows,
                        &step,
                        &examples_revisions,
                        now,
                    )?
                    .into_iter();
                    let first = planned
                        .next()
                        .ok_or_else(|| internal("a step with no command".to_owned()))?;
                    further = planned.collect();
                    let payload = Payload::Admission(first.built.admission.clone());
                    composite = Some(first);
                    payload
                }
                Named::ProfileSave(decision) => {
                    build_profile_save(decision, &records, &rows)?.payload
                }
                Named::ProfileDelete(decision) => build_profile_delete(decision, &rows)?.payload,
                Named::EnrollClient(decision) => {
                    let enrollment =
                        enrollment::build_enrollment(store, &records, decision, now)?.0;
                    let mut payloads =
                        enrollment::enrollment_payloads(&enrollment, &decision.grants).into_iter();
                    let first = payloads
                        .next()
                        .ok_or_else(|| internal("an enrollment with no record".to_owned()))?;
                    granted = payloads.collect();
                    first
                }
                Named::Recovery(decision) => Payload::IntegrityRecovery(
                    store
                        .recovery_payload(decision.resolution)
                        .map_err(store_error)?,
                ),
                Named::Schedule(_) => scheduled.ok_or_else(|| {
                    internal("a schedule challenge without its payload".to_owned())
                })?,
                // The root's ID is drawn here; the decision carries it back from the payload.
                Named::RegisterRoot(decision) => Payload::RootRegistration(
                    crate::roots::build_registration(
                        store,
                        &owner.paths.support,
                        decision,
                        "/params/register_root",
                        &crate::roots::new_root_id(now)?,
                    )?
                    .0,
                ),
                Named::GrantCapability(decision) => {
                    store.settle_expired_enrollments(now).map_err(store_error)?;
                    crate::grants::challenge_payload(store, &records, decision)?
                }
                Named::Retention(choice) => Payload::RetentionSettings(choice.clone()),
                Named::DisableCommand(decision) => {
                    lifecycle::listed(&owner, &decision.command_id)?;
                    lifecycle::disable_payload(decision)
                }
                Named::Secret(..)
                | Named::SecretImport(_)
                | Named::SecretAdd(_)
                | Named::ConfirmRun(_)
                | Named::RestoreCommand(_)
                | Named::SetButtons(_)
                | Named::SetScheduleTiming(_)
                | Named::Settings(_)
                | Named::Setup(_)
                | Named::Asked(_) => {
                    return Err(internal(
                        "a challenge with no record outside its own path".to_owned(),
                    ));
                }
            };
            let mut covered = match &composite {
                Some(first) => first.payloads(),
                None => vec![payload.clone()],
            };
            covered.extend(granted);
            for planned in &further {
                covered.extend(planned.payloads());
            }
            let fingerprint = presence::decisions_fingerprint(&covered);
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
            let payload = Some(to_map(&payload)?);
            let readmissions = nonempty(
                further
                    .iter()
                    .map(|planned| {
                        Ok::<_, Box<ProtocolError>>(Readmission {
                            payload: to_map(&Payload::Admission(planned.built.admission.clone()))?,
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            );
            let child_admissions = match &composite {
                Some(first) => nonempty(
                    first
                        .children
                        .iter()
                        .map(readmission_of)
                        .collect::<Result<Vec<_>, _>>()?,
                ),
                None => None,
            };
            let reacknowledgments = match &composite {
                Some(first) => nonempty(
                    first
                        .reacknowledged
                        .iter()
                        .map(readmission_of)
                        .collect::<Result<Vec<_>, _>>()?,
                ),
                None => None,
            };
            Ok::<_, Box<ProtocolError>>(DecisionChallengeResult {
                challenge: PresenceChallenge {
                    presence_assertion: PRESENCE_ASSERTION_VERSION,
                    challenge: value,
                    decision_fingerprint: fingerprint,
                    issued_at: to_time(now),
                    expires_at: to_time(expires_at),
                },
                payload,
                readmissions,
                child_admissions,
                reacknowledgments,
                setting_changes: None,
            })
        })
        .await
        .map_err(internal)??;
    to_map(&issued)
}

/// `decision.challenge` for a restore: every check `decision.restore_command` runs before
/// presence, then a challenge whose fingerprint covers the operation and the command, since a
/// restore appends no record (`spec/policy/presence.md`). The answer carries no payload.
async fn restore_challenge(
    shared: &Arc<Shared>,
    command_id: String,
    value: String,
    now: i64,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    lifecycle::prepare_restore(shared, &command_id, now).await?;
    bare_challenge(
        shared,
        presence::restore_fingerprint(&command_id),
        value,
        now,
    )
    .await
}

/// A challenge for `fingerprint` that answers no payload: a restore's, or one for a decision the
/// settings file's `presence.also_ask_for` adds presence to, whose own checks run when the
/// decision arrives.
async fn bare_challenge(
    shared: &Arc<Shared>,
    fingerprint: String,
    value: String,
    now: i64,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    shared
        .with_store(move |store| {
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

/// `decision.challenge` for a per-run confirmation: the checks `decision.confirm_run` runs
/// before presence, then a challenge whose decision fingerprint is the run's invocation
/// fingerprint and which names the run, so its assertion confirms that run and no other
/// (`spec/policy/decisions.md`, `decision.confirm_run`). It expires with the confirmation when
/// that comes first, so Touch ID is never asked for a run that can no longer start
/// (`spec/policy/presence.md`). Nothing is appended, so the answer carries no payload.
async fn confirm_run_challenge(
    shared: &Arc<Shared>,
    choice: overcoil_protocol::decisions::ConfirmRunChoice,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let mut random = [0u8; 32];
    platform::random_bytes(&mut random).map_err(|e| internal(e.to_string()))?;
    let value = base64::encode_url(&random);
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let issued = shared
        .with_store(move |store| {
            let (fingerprint, confirmation_expires) =
                confirmations::challenged(&owner, store, &choice, now)?;
            let expires_at =
                crate::presence_settings::challenge_expiry(store, now)?.min(confirmation_expires);
            store
                .issue_challenge(&ChallengeRow {
                    challenge: value.clone(),
                    decision_fingerprint: fingerprint.clone(),
                    issued_at: now,
                    expires_at,
                    consumed: false,
                    run_id: Some(choice.run_id.clone()),
                })
                .map_err(store_error)?;
            Ok::<_, Box<ProtocolError>>(DecisionChallengeResult {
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
        .map_err(internal)??;
    to_map(&issued)
}

/// A list, or none when it is empty, as an optional member of a result.
fn nonempty<T>(items: Vec<T>) -> Option<Vec<T>> {
    (!items.is_empty()).then_some(items)
}

/// A re-acknowledged flow's admission as the challenge answers it.
fn readmission_of(group: &Group) -> Result<Readmission, Box<ProtocolError>> {
    Ok(Readmission {
        payload: to_map(&group.payload())?,
    })
}

/// Checks a decision's assertion when the decision needs one, or carries one anyway, and returns
/// the challenge the append must consume.
pub(crate) fn checked_presence(
    shared: &Shared,
    store: &Store,
    required: bool,
    assertion: Option<&PresenceAssertion>,
    fingerprint: &str,
    now: i64,
) -> Result<Option<String>, Box<ProtocolError>> {
    checked_presence_for(shared, store, required, assertion, fingerprint, None, now)
}

/// [`checked_presence`] for a decision about one run, `run_id`, or about none: a challenge binds
/// a decision only when it was issued for the same run, or for none, so an assertion obtained
/// for another run's confirmation, or a run's for a decision that appends a record, is
/// `decision_mismatch` even when the fingerprints agree.
pub(crate) fn checked_presence_for(
    shared: &Shared,
    store: &Store,
    required: bool,
    assertion: Option<&PresenceAssertion>,
    fingerprint: &str,
    run_id: Option<&str>,
    now: i64,
) -> Result<Option<String>, Box<ProtocolError>> {
    if !required && assertion.is_none() {
        return Ok(None);
    }
    let issued = assertion
        .map(|a| store.challenge(&a.challenge))
        .transpose()
        .map_err(store_error)?
        .flatten()
        .map(|row| {
            IssuedChallenge {
                challenge: row.challenge,
                decision_fingerprint: row.decision_fingerprint,
                expires_at_ms: row.expires_at,
                used: row.consumed,
            }
            .for_run(row.run_id.as_deref(), run_id)
        });
    shared
        .presence
        .verify(issued.as_ref(), assertion, fingerprint, now)
        .map_err(presence_refused)?;
    // Last, so an assertion any earlier rule refuses is refused for that reason: whether its
    // method counts is the chain's `presence.allow_password` in force now.
    if let Some(assertion) = assertion
        && !crate::presence_settings::InForce::read(store)
            .map_err(store_error)?
            .accepts(assertion.method)
    {
        return Err(presence_refused(Refusal::PasswordNotAllowed));
    }
    Ok(assertion.map(|a| a.challenge.clone()))
}

/// `decision.admit`: the admission appended, with its presence assertion checked and its
/// challenge consumed in the same transaction when the decision needs one. With `readmit`, the
/// step re-approves several unchanged commands after a re-trust: each must repeat its prior
/// approval, one assertion always covers the whole step, and each command's admission is
/// appended in turn in one transaction (`spec/policy/decisions.md`,
/// re-approving unchanged commands together).
async fn admit(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionAdmitParams = parse_params(params)?;
    let examples_revisions = ExamplesSeen::revisions(
        shared,
        std::iter::once(&params.decision)
            .chain(&params.readmit)
            .flat_map(ExamplesSeen::named),
    )
    .await;
    // Approving a version decides about the schedules its file holds: the scheduler is held,
    // and what came due before it is settled under the rules in force until then.
    let held = shared.scheduler.lock().await;
    crate::scheduler::evaluate_held(shared)
        .await
        .map_err(internal)?;
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let result = shared
        .with_store(move |store| {
            let records = store.records().map_err(store_error)?;
            let rows = store.profiles().map_err(store_error)?;
            let step: Vec<&AdmissionDecision> = std::iter::once(&params.decision)
                .chain(&params.readmit)
                .collect();
            let planned = plan_step(
                &owner,
                store,
                &records,
                &rows,
                &step,
                &examples_revisions,
                now,
            )?;
            // One assertion covers the step: an admission needs one (`records.json`), so every
            // approval is one tap, whatever else the step appends, unless the chain's
            // `presence.approve_version` in force turned that tap off.
            let required = presence::requires_presence(PayloadKind::Admission, false)
                && crate::presence_settings::asked(store, PresenceDecision::ApproveVersion)?;
            let covered: Vec<Payload> = planned.iter().flat_map(Planned::payloads).collect();
            let fingerprint = presence::decisions_fingerprint(&covered);
            let challenge = checked_presence(
                &owner,
                store,
                required,
                params.presence.as_ref(),
                &fingerprint,
                now,
            )?;
            let mut payloads = Vec::new();
            let mut writes: Vec<ProfileWrite> = Vec::new();
            let mut schedule_writes = Vec::new();
            let own: Vec<String> = planned
                .iter()
                .map(|planned| planned.built.admission.command_id.clone())
                .collect();
            for planned in &planned {
                let with_it = planned
                    .children
                    .iter()
                    .map(|child| first_grants_of(&child.admission, &records, &rows))
                    .collect::<Result<Vec<_>, _>>()?;
                for (payload, write) in with_it.iter().flatten().chain(&planned.built.first_grants)
                {
                    // Two commands granting the same preset for the first time store it once.
                    if writes.iter().all(|stored| stored.name != write.name) {
                        payloads.push(payload.clone());
                        writes.push(write.clone());
                    }
                }
                payloads.extend(planned.payloads());
                schedule_writes.extend(planned.scheduled.iter().cloned());
            }
            let admissions = store
                .append_admission_decision(
                    payloads,
                    &writes,
                    &schedule_writes,
                    challenge.as_deref(),
                    now,
                )
                .map_err(|error| match error {
                    StoreError::ScheduleChanged { .. } => {
                        crate::schedules::Refusal::Schedule("state_mismatch").error()
                    }
                    other => store_error(other),
                })?
                .into_iter()
                .filter_map(|record| match record.payload {
                    Payload::Admission(admission) => {
                        Some((record.seq, record.recorded_at, admission))
                    }
                    _ => None,
                });
            // The step's own commands are its decision's and each `readmit` entry's, in order;
            // every other admission is a re-acknowledged flow's.
            let mut first = None;
            let mut readmitted: Vec<Readmitted> = Vec::new();
            let mut appended: Vec<Readmitted> = Vec::new();
            for (seq, recorded_at, admission) in admissions {
                let entry = Readmitted {
                    command_id: admission.command_id.clone(),
                    seq,
                    generation: admission.generation,
                };
                if first.is_none() && Some(&admission.command_id) == own.first() {
                    first = Some((seq, recorded_at, admission));
                } else if first.is_some()
                    && own.get(readmitted.len() + 1) == Some(&admission.command_id)
                {
                    readmitted.push(entry);
                } else {
                    appended.push(entry);
                }
            }
            let (seq, recorded_at, first) =
                first.ok_or_else(|| internal("the append wrote no admission".to_owned()))?;
            invalidate_after(&owner, store, now);
            // A schedule blocked for review no longer waits once its version is approved, so
            // its notice is taken back (`ARCHITECTURE.md` §9.5).
            for command_id in &own {
                owner.notified.clear(
                    owner.notifier.as_ref(),
                    &crate::notifications::blocked_item(command_id),
                );
            }
            Ok::<_, Box<ProtocolError>>(DecisionAdmitResult {
                seq,
                recorded_at,
                generation: first.generation,
                decision_fingerprint: fingerprint,
                readmitted: nonempty(readmitted),
                appended: nonempty(appended),
            })
        })
        .await
        .map_err(internal)??;
    crate::scheduler::evaluate_held(shared)
        .await
        .map_err(internal)?;
    drop(held);
    shared.waiter.nudge();
    shared.executor.notify_one();
    to_map(&result)
}

/// What one command of an admission step appends: what [`build_admission`] built, with a flow's
/// `flow` member, and the flows the decision re-acknowledges.
struct Planned {
    built: Built,
    /// What approving the version does to the schedules its file holds, which appends no
    /// record: the admission is their enablement.
    scheduled: Vec<ScheduleWrite>,
    /// For a flow, the admission of each child approved with it, appended before the flow's.
    children: Vec<Group>,
    /// Appended after the admission.
    reacknowledged: Vec<Group>,
}

impl Planned {
    /// Every record this command appends but the presets it grants for the first time, in the
    /// order appended and the decision fingerprint covers (`spec/policy/presence.md`): each child
    /// a flow's approval approves with it, the admission, then each flow the decision
    /// re-acknowledges.
    fn payloads(&self) -> Vec<Payload> {
        self.children
            .iter()
            .map(Group::payload)
            .chain(std::iter::once(Payload::Admission(
                self.built.admission.clone(),
            )))
            .chain(self.reacknowledged.iter().map(Group::payload))
            .collect()
    }
}

/// Every check of an admission step but presence, in the order `spec/policy/decisions.md` gives
/// (`readmission::check_step`): each command's admission built as an ordinary admission's, a flow's own rules, the flows each re-acknowledges, and for a step
/// of several commands, each one's prior approval, read now.
fn plan_step(
    shared: &Shared,
    store: &Store,
    records: &[ChainRecord],
    rows: &[ProfileRow],
    step: &[&AdmissionDecision],
    examples: &BTreeMap<String, Option<String>>,
    now: i64,
) -> Result<Vec<Planned>, Box<ProtocolError>> {
    let catalogue = shared.catalogue();
    let composition = Composition::from_catalogue(&catalogue);
    let priors = if step.len() > 1 {
        let ids: Vec<String> = step
            .iter()
            .map(|decision| decision.command_id.clone())
            .collect();
        readmission::offers(store, &catalogue, &ids, &|entry| {
            let Some(id) = entry.id.as_deref() else {
                return Ok(false);
            };
            examples_failed(
                store,
                &catalogue,
                entry,
                examples.get(id).cloned().flatten(),
            )
        })
        .map_err(store_error)?
    } else {
        BTreeMap::new()
    };
    let recorded = if step.len() > 1 {
        let ids: Vec<String> = step
            .iter()
            .map(|decision| decision.command_id.clone())
            .collect();
        readmission::recorded_buttons(store, &ids).map_err(store_error)?
    } else {
        BTreeMap::new()
    };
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
    // A step of several commands carries each one's prior approval over; a single command is
    // approved under its file's run setting.
    let rule = if step.len() > 1 {
        PolicyRule::PriorApproval
    } else {
        PolicyRule::RunSetting
    };
    readmission::check_step(
        step,
        |at, decision| {
            let planned = plan_one(&ctx, at, decision, rule)?;
            // A re-approval repeats its prior approval only while the file lists no button
            // that approval didn't record.
            if let Some(buttons) = recorded.get(&decision.command_id)
                && planned
                    .built
                    .admission
                    .recorded_buttons()
                    .iter()
                    .any(|button| !buttons.contains(button))
            {
                return Err(readmission::refused(
                    &decision.command_id,
                    "differs_from_prior_approval",
                ));
            }
            Ok(planned)
        },
        |id| priors.get(id).cloned(),
    )
}

/// One command of an admission step: every rule of `decision.admit` for it, then for a flow the
/// rules its approval adds, and the flows it re-acknowledges, each judged against the records
/// with everything appended before it.
fn plan_one(
    ctx: &Deciding<'_>,
    at: &str,
    decision: &AdmissionDecision,
    rule: PolicyRule,
) -> Result<Planned, Box<ProtocolError>> {
    let seen = ExamplesSeen::read(
        ctx.store,
        &decision.command_id,
        ctx.examples.get(&decision.command_id).cloned().flatten(),
    )?;
    let mut built = build_admission(
        at,
        ctx.catalogue,
        decision,
        ctx.records,
        ctx.rows,
        Some(&seen),
        rule,
    )?;
    // A step of several commands repeats prior approvals and approves nothing else.
    if rule == PolicyRule::PriorApproval && !decision.approve_children.is_empty() {
        return Err(invalid(
            &format!("{at}/approve_children"),
            "Re-approving commands together approves no child with a flow.",
        ));
    }
    let appended = decide::appended_of(at, decision);
    let mut pending = Vec::new();
    let mut children = Vec::new();
    if let Some(flow) = built.flow.clone() {
        let plan = decide::plan_flow(ctx, at, decision, &flow)?;
        built.admission.flow = Some(Box::new(plan.flow));
        children = plan.children;
    }
    pending.extend(children.iter().map(Group::payload));
    // The schedules' requirements read every child approved with the flow as if its admission
    // were appended, as the flow's own rules read it, so the verdict is the one over the pins
    // the flow's admission records (`spec/policy/decisions.md`, approving a flow, rule 2).
    let before = decide::extended(ctx.records, &pending, ctx.now);
    let scheduled = match crate::schedules::present_entry(ctx.catalogue, &decision.command_id) {
        Some(entry) => crate::schedules::approved_schedules(
            at,
            ctx.shared,
            ctx.catalogue,
            ctx.store,
            &before,
            &built.admission,
            entry,
            ctx.rows,
            ctx.now,
        )?,
        None => Vec::new(),
    };
    pending.push(Payload::Admission(built.admission.clone()));
    let own = appended
        .iter()
        .rposition(|item| matches!(item, Appended::Head(_)))
        .unwrap_or(0);
    let reacknowledged = decide::reacknowledge(
        ctx,
        &appended,
        decide::list_after(&appended, own),
        &mut pending,
    )?;
    Ok(Planned {
        built,
        scheduled,
        children,
        reacknowledged,
    })
}

/// Whether the status the runtime holds for an entry's executable digest and the examples
/// revision given is `failed`, as `example.list` reports it.
pub(crate) fn examples_failed(
    store: &Store,
    catalogue: &Catalogue,
    entry: &Entry,
    revision: Option<String>,
) -> Result<bool, StoreError> {
    let (Some(id), Some(digest), Some(revision)) = (
        entry.id.as_deref(),
        entry.executable_digest.as_deref(),
        revision,
    ) else {
        return Ok(false);
    };
    let rows = store.verifications_of(id)?;
    Ok(
        crate::verification::current_status(catalogue, &rows, digest, &revision).0
            == VerificationStatus::Failed,
    )
}

/// `decision.reject`: the person's note on the command's current revision, which appends no
/// record.
async fn reject(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionRejectParams = parse_params(params)?;
    if params.note.is_empty() {
        return Err(invalid("/params/note", "A rejection carries a note."));
    }
    if params.note.len() > MAX_NOTE_BYTES {
        return Err(error::error(
            "too_large",
            "The note is longer than a rejection carries.",
            Some("/params/note"),
            json!({"limit": MAX_NOTE_BYTES, "unit": "bytes"}),
        ));
    }
    let catalogue = shared.catalogue();
    let entry = entry_by_id(&catalogue, &params.command_id, "/params/command_id")?;
    let Some(full_file_revision) = entry.full_file_revision.clone() else {
        return Err(error::error(
            "command_invalid",
            "The command has no current revision to reject.",
            Some("/params/command_id"),
            json!({}),
        ));
    };
    let note = ReviewNote {
        command_id: params.command_id.clone(),
        full_file_revision,
        note: params.note,
        recorded_at: shared.now_ms(),
    };
    let result = DecisionRejectResult {
        command_id: note.command_id.clone(),
        full_file_revision: note.full_file_revision.clone(),
        recorded_at: to_time(note.recorded_at),
    };
    shared
        .with_store(move |store| store.record_review_note(&note))
        .await
        .map_err(internal)?
        .map_err(store_error)?;
    to_map(&result)
}

/// What a profile decision appends: its record, the revision row it writes when it saves one,
/// and the name and revision the result reports.
pub(crate) struct BuiltProfile {
    payload: Payload,
    write: Option<ProfileWrite>,
    name: String,
    revision: u64,
}

fn profile_name(name: &str) -> Result<(), Box<ProtocolError>> {
    if profile_rules::is_profile_name(name) {
        Ok(())
    } else {
        Err(invalid(
            "/params/decision/name",
            "A profile name is lowercase words joined by hyphens.",
        ))
    }
}

fn revision_conflict(current: Option<u64>) -> Box<ProtocolError> {
    let message = match current {
        Some(revision) => {
            format!("The profile is at revision {revision}, not the one the decision names.")
        }
        None => {
            "No profile of that name is stored, so there is no revision to start from.".to_owned()
        }
    };
    error::error(
        "revision_conflict",
        message,
        Some("/params/decision"),
        json!({"current_revision": current.map(|revision| revision.to_string())}),
    )
}

/// The `profile_definition` a save appends and the revision it writes
/// (`spec/policy/decisions.md`).
pub(crate) fn build_profile_save(
    decision: &ProfileSaveDecision,
    records: &[ChainRecord],
    rows: &[ProfileRow],
) -> Result<BuiltProfile, Box<ProtocolError>> {
    profile_name(&decision.name)?;
    let profile = profile_rules::validate(&Value::Object(decision.profile.clone())).map_err(
        |error| match error {
            ProfileError::Invalid { field } => invalid(
                &format!("/params/decision/profile{field}"),
                "The profile breaks the profile schema here.",
            ),
            ProfileError::Protected { field, name, entry } => invalid(
                &format!("/params/decision/profile{field}"),
                &format!(
                    "{name} is protected by the registry entry {entry}, so no profile may offer it."
                ),
            ),
            ProfileError::Registry(reason) => internal(reason),
        },
    )?;
    let current = rows.iter().find(|row| row.name == decision.name);
    let preset = match (decision.base_revision, current) {
        (None, None) => None,
        (Some(base), Some(row)) if base == row.revision => row.preset.clone(),
        (_, current) => return Err(revision_conflict(current.map(|row| row.revision))),
    };
    let revision = ChainView::new(records)
        .last_profile_revision(&decision.name)
        .map_or(1, |last| last + 1);
    let definition_json = serde_json::to_string(&profile).map_err(|e| internal(e.to_string()))?;
    Ok(BuiltProfile {
        payload: Payload::ProfileDefinition(ProfileDefinition {
            definition_digest: profiles::definition_digest(&profile),
            name: decision.name.clone(),
            revision,
        }),
        write: Some(ProfileWrite {
            name: decision.name.clone(),
            revision,
            preset,
            definition_json,
        }),
        name: decision.name.clone(),
        revision,
    })
}

/// The `profile_deletion` a delete appends (`spec/policy/decisions.md`).
pub(crate) fn build_profile_delete(
    decision: &ProfileDeleteDecision,
    rows: &[ProfileRow],
) -> Result<BuiltProfile, Box<ProtocolError>> {
    profile_name(&decision.name)?;
    let Some(row) = rows.iter().find(|row| row.name == decision.name) else {
        return Err(error::error(
            "not_found",
            format!("No profile is named {}.", decision.name),
            Some("/params/decision/name"),
            json!({"resource": "profile"}),
        ));
    };
    if row.revision != decision.revision {
        return Err(revision_conflict(Some(row.revision)));
    }
    Ok(BuiltProfile {
        payload: Payload::ProfileDeletion(ProfileDeletion {
            name: decision.name.clone(),
            revision: decision.revision,
        }),
        write: None,
        name: decision.name.clone(),
        revision: decision.revision,
    })
}

/// Who makes a profile change: the person on the approval channel, with the request it answers
/// when it names one, or an agent on the protocol endpoint, which changes only a profile no
/// approval in force names (`spec/policy/decisions.md`, profiles the agent changes).
pub(crate) enum ProfileActor {
    Person(Option<crate::requests::Answering>),
    Agent,
}

/// Appends a profile decision: presence when an admitted command names the profile, the record
/// and its rows, and the commands that now need the person's acknowledgment. An agent's change
/// of a profile an admitted command names is refused with `profile_in_use`; that it names none is
/// decided with the store held, so no approval can name it before the append.
pub(crate) async fn append_profile_decision(
    shared: &Arc<Shared>,
    build: impl FnOnce(&[ChainRecord], &[ProfileRow]) -> Result<BuiltProfile, Box<ProtocolError>>
    + Send
    + 'static,
    presence_assertion: Option<PresenceAssertion>,
    actor: ProfileActor,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let result = shared
        .with_store(move |store| {
            let answering = match &actor {
                ProfileActor::Person(answering) => answering.as_ref(),
                ProfileActor::Agent => None,
            };
            if let Some(answering) = answering {
                answering.check(store, now)?;
            }
            let records = store.records().map_err(store_error)?;
            let rows = store.profiles().map_err(store_error)?;
            let built = build(&records, &rows)?;
            let users = ChainView::new(&records).admitted_users(&built.name);
            if matches!(actor, ProfileActor::Agent) && !users.is_empty() {
                return Err(error::error(
                    "profile_in_use",
                    "An approved command uses this profile, so only the person changes it; ask with request.create.",
                    Some("/params/name"),
                    json!({"commands": users}),
                ));
            }
            let required = presence::requires_presence(built.payload.kind(), !users.is_empty())
                && crate::presence_settings::asked(store, PresenceDecision::ProfileInUse)?;
            let fingerprint = presence::decision_fingerprint(&built.payload);
            let challenge = checked_presence(
                &owner,
                store,
                required,
                presence_assertion.as_ref(),
                &fingerprint,
                now,
            )?;
            let writes: Vec<ProfileWrite> = built.write.into_iter().collect();
            let request_id = answering.map(|answering| answering.request_id.as_str());
            let record = store
                .append_answering(
                    vec![built.payload],
                    &writes,
                    request_id,
                    challenge.as_deref(),
                    now,
                )
                .map_err(store_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            invalidate_after(&owner, store, now);
            Ok::<_, Box<ProtocolError>>(DecisionProfileResult {
                seq: record.seq,
                recorded_at: record.recorded_at,
                name: built.name,
                revision: built.revision,
                decision_fingerprint: fingerprint,
                needs_acknowledgment: users,
            })
        })
        .await
        .map_err(internal)??;
    to_map(&result)
}

/// `decision.profile_save`: a profile created or edited.
async fn profile_save(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionProfileSaveParams = parse_params(params)?;
    let answering = crate::requests::Answering::named(
        params.request_id,
        ClientRequestKind::ProfileSave,
        &params.decision,
    )?;
    let decision = params.decision;
    append_profile_decision(
        shared,
        move |records, rows| build_profile_save(&decision, records, rows),
        params.presence,
        ProfileActor::Person(answering),
    )
    .await
}

/// An agent's own profile change, on the protocol endpoint: its parameters are the decision's,
/// so a fault the decision's checks place under `/params/decision` is placed under `/params`.
pub(crate) async fn agent_profile_change(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
    delete: bool,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let answer = if delete {
        let decision: ProfileDeleteDecision = parse_params(params)?;
        append_profile_decision(
            shared,
            move |_, rows| build_profile_delete(&decision, rows),
            None,
            ProfileActor::Agent,
        )
        .await
    } else {
        let decision: ProfileSaveDecision = parse_params(params)?;
        append_profile_decision(
            shared,
            move |records, rows| build_profile_save(&decision, records, rows),
            None,
            ProfileActor::Agent,
        )
        .await
    };
    answer.map_err(|mut refusal| {
        refusal.field = refusal
            .field
            .as_deref()
            .map(|field| field.replacen("/params/decision", "/params", 1));
        refusal
    })
}

/// `decision.profile_delete`: a profile deleted at its current revision.
async fn profile_delete(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionProfileDeleteParams = parse_params(params)?;
    let answering = crate::requests::Answering::named(
        params.request_id,
        ClientRequestKind::ProfileDelete,
        &params.decision,
    )?;
    let decision = params.decision;
    append_profile_decision(
        shared,
        move |_, rows| build_profile_delete(&decision, rows),
        params.presence,
        ProfileActor::Person(answering),
    )
    .await
}

/// `decision.recover`: the store closes the chain in lockdown and starts a new one with the
/// person's resolution, consuming the presence challenge its payload binds; then the runtime
/// serves from the new chain. Only a store in lockdown recovers (`not_in_lockdown` otherwise),
/// and presence is always required.
async fn recover(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionRecoverParams = parse_params(params)?;
    // No managed write swaps the catalogue while the recovery replaces it.
    let _writer = shared.writer.lock().await;
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let result = shared
        .with_store(move |store| {
            let resolution = params.decision.resolution;
            let payload = Payload::IntegrityRecovery(
                store.recovery_payload(resolution).map_err(store_error)?,
            );
            let fingerprint = presence::decision_fingerprint(&payload);
            let challenge = checked_presence(
                &owner,
                store,
                true,
                params.presence.as_ref(),
                &fingerprint,
                now,
            )?
            .ok_or_else(|| internal("a recovery without its challenge".to_owned()))?;
            // A flow's run the coordinator hasn't found in lockdown yet gets the lockdown
            // recorded now, while it is still the store's, so the stop it reports outlives the
            // chain this recovery replaces.
            let observed_at = owner.lockdown().map_or(now, |(_, since)| since);
            for flow_run_id in store.running_flows().map_err(store_error)? {
                store
                    .record_flow_lockdown(&flow_run_id, observed_at, &mut flows::never)
                    .map_err(store_error)?;
            }
            let recovered = store
                .recover_chain(resolution, &challenge, now)
                .map_err(store_error)?;
            // The values the file states are judged against the new chain before the current
            // defaults apply again.
            owner.settings.settle(false);
            serve_new_chain(&owner, store, now);
            invalidate_after(&owner, store, now);
            let (Some(first), Some(last)) = (recovered.records.first(), recovered.records.last())
            else {
                return Err(internal("a recovery that wrote no record".to_owned()));
            };
            Ok::<_, Box<ProtocolError>>(DecisionRecoverResult {
                resolution,
                seq: last.seq,
                recorded_at: first.recorded_at.clone(),
                carried: recovered.carried,
                decision_fingerprint: fingerprint,
            })
        })
        .await
        .map_err(internal)??;
    crate::settings_file::reload(shared).await;
    to_map(&result)
}

/// Serves from the chain a recovery just started: its roots, a catalogue scanned from them, and
/// its key for commitments, and marks the roots to be watched again. The recovery is already
/// committed, so a scan that fails is reported and the previous catalogue served until the next
/// reconciliation (`crate::watching`); nothing runs from it that the gates, reading the new
/// chain, would not allow.
fn serve_new_chain(shared: &Shared, store: &mut Store, now: i64) {
    if let Some(key) = store.commitment_key() {
        *shared
            .commitment_key
            .write()
            .unwrap_or_else(PoisonError::into_inner) = *key.as_bytes();
    }
    let loaded = catalogue::registered_roots(store).and_then(|roots| {
        catalogue::load(store, &roots, now, &shared.reach()).map(|catalogue| (roots, catalogue))
    });
    match loaded {
        Ok((roots, catalogue)) => {
            *shared.roots.write().unwrap_or_else(PoisonError::into_inner) = roots;
            shared.set_catalogue(catalogue);
            // The new chain's roots are watched once the recovery lets go of the writer.
            shared.watching.mark(true);
        }
        Err(error) => {
            eprintln!(
                "overcoil-runtime: scanning the roots of the recovered chain failed: {error}"
            );
            shared
                .log
                .failed(crate::runtime_log::Failure::CatalogueScan(
                    crate::runtime_log::CatalogueScan::RecoveredChain,
                ));
        }
    }
}
