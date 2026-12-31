//! Verifications (`spec/results/verification.md`): `verify.request` and `verify.status`, the
//! runs a verification requests, and the record written once its last run has finished, whose
//! shape is `spec/results/verification.schema.json`.
//!
//! Every repetition is an ordinary run through every gate, recorded in the request transaction
//! with the verification. Nothing here decides a gate: the request and the verifier runs are
//! decided by [`crate::gates`] exactly as a principal's run is, judged against the principal
//! that requested the verification. What the engine resolves, and all it resolves, is whether
//! each run ended on its own and what the documents it left say, through
//! [`overcoil_engine::verify`]. A passed verification says the recorded cases passed on that
//! revision; nothing here calls a command safe or correct.
//!
//! The runs of one verification go one after another ([`overcoil_store::runs`]'s queue), and the
//! executor's loop calls [`sweep`] after every attempt: it requests the verifier run for a
//! repetition that ended and names one, and writes the record of a verification whose runs have
//! all ended, whatever ended them. The cases a verification requested are held in memory for its
//! record; after a restart they are read again from the examples folder, and a folder whose
//! revision has changed since leaves every repetition unevaluated.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use overcoil_catalogue::{Catalogue, Composition, Entry};
use overcoil_engine::bind::{self, Bound, BoundVersion2};
use overcoil_engine::diagnostic::ResultsDiagnosticCode;
use overcoil_engine::example::{
    ChildOutputs, Example, case_values, case_values_version_2, verifier_declarations_usable,
    verifier_version_2_usable,
};
use overcoil_engine::findings;
use overcoil_engine::result::MAX_RESULT_BYTES;
use overcoil_engine::verify::{self as judge, RepetitionFacts, VerifierFacts};
use overcoil_format::Severity;
use overcoil_format::v2;
use overcoil_protocol::envelope::Request;
use overcoil_protocol::ops::{
    ExampleVerification, ReviewState, VerificationStatus, VerifyCase, VerifyRepetition,
    VerifyRequestParams, VerifyRequestResult, VerifyRun, VerifyState, VerifyStatusParams,
    VerifyStatusResult,
};
use overcoil_store::invocation::ConfirmationPolicy;
use overcoil_store::runs::{NewConfirmation, RequestDecision, RunRow, is_terminal};
use overcoil_store::verifications::{
    NewVerification, VerificationOutcome, VerificationRecordRow, VerificationRun,
};

use crate::chain::ChainView;
use crate::confirmations;
use crate::digests;
use crate::error;
use crate::examples;
use crate::gates::{self, Facts};
use overcoil_protocol::decisions::{DECISION_VERIFY_PROPOSAL, DecisionVerifyProposalParams};

use crate::ops::{
    self, Answer, Caller, answer, internal, new_id, parse_params, resolve_identified, to_map,
};
use crate::proposals::check_revision;
use crate::server::Shared;

use overcoil_engine::diagnostic::ResultsDiagnostic;
use overcoil_engine::example::AssertionCheck;
use overcoil_engine::result::ResultStatus;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::RunState;
use overcoil_protocol::string_enum;
use overcoil_protocol::{CommandId, RunId, Time, VerificationId};
use overcoil_store::instant::to_time;

/// The one verification record version this crate writes, carried in `overcoil_verification`.
pub const VERIFICATION_VERSION: u32 = 1;

/// 64 lowercase hexadecimal digits.
pub type Digest = String;

string_enum! {
    /// How a completed verification came out.
    pub enum VerificationState {
        Passed = "passed",
        Failed = "failed",
        Incomplete = "incomplete",
    }
}

/// What one completed verification recorded. This is the object `verify.status` carries in
/// `record`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationRecord {
    pub overcoil_verification: u32,
    pub verification_id: VerificationId,
    pub command_id: CommandId,
    /// The command file the verification ran, byte for byte.
    pub full_file_revision: Digest,
    /// What the record is about: another file with this digest behaves the same.
    pub executable_digest: Digest,
    pub examples_revision: Digest,
    pub started_at: Time,
    pub completed_at: Time,
    pub state: VerificationState,
    pub cases: Vec<VerifiedCase>,
}

/// One case's repetitions and their aggregate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedCase {
    pub case: String,
    /// True when every repetition passed, false when one failed, null when none failed and one
    /// was never evaluated.
    pub passed: Option<bool>,
    pub repetitions: Vec<Repetition>,
}

/// One run of a case and its evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repetition {
    pub run_id: RunId,
    pub state: RunState,
    /// Engine-resolved. Null means the repetition was never evaluated.
    pub passed: Option<bool>,
    /// One outcome per assertion, in the order `example.json` writes them.
    pub assertions: Vec<AssertionOutcome>,
    pub verifier: Option<VerifierOutcome>,
    pub diagnostics: Vec<ResultsDiagnostic>,
}

pub use overcoil_engine::verify::AssertionFailure;

/// The outcome of one assertion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssertionOutcome {
    pub check: AssertionCheck,
    pub path: String,
    pub artifact: Option<String>,
    pub passed: bool,
    /// Null when the assertion held.
    pub reason: Option<AssertionFailure>,
}

/// What the verifier's own run produced. `status` is the verifier's statement; `passed` is the
/// engine's reading of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifierOutcome {
    pub command_id: CommandId,
    pub executable_digest: Digest,
    pub run_id: RunId,
    pub state: RunState,
    pub status: Option<ResultStatus>,
    pub passed: Option<bool>,
}

/// The largest total of a verifier's copied inputs, in bytes (`spec/results/run-directories.md`).
pub const VERIFY_INPUT_BOUND: u64 = 268_435_456;

/// The `spawn_error` of a verifier run whose inputs exceeded [`VERIFY_INPUT_BOUND`], which
/// started no process: the repetition it checks stays unevaluated and reports
/// `verify_input_too_large`.
pub const VERIFY_INPUT_TOO_LARGE: &str = "verify_input_too_large";

/// The cases one verification requested, as it read them, with the folder each was read from
/// and, for a flow, the outputs type of each sub-flow its steps name, read with them.
#[derive(Debug, Clone)]
struct Plan {
    cases: BTreeMap<String, Example>,
    folders: BTreeMap<String, PathBuf>,
    sub_flows: BTreeMap<String, ChildOutputs>,
}

/// What the runtime holds for the verifications in progress.
#[derive(Default)]
pub struct Verifications {
    plans: Mutex<HashMap<String, Plan>>,
    /// Held for each sweep, so a verifier run is requested before any record is judged and two
    /// sweeps never write the same record.
    progress: tokio::sync::Mutex<()>,
}

impl Verifications {
    /// Whether any is in progress.
    pub(crate) fn any(&self) -> bool {
        !self
            .plans
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }

    fn plan(&self, verification_id: &str) -> Option<Plan> {
        self.plans
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(verification_id)
            .cloned()
    }

    fn hold(&self, verification_id: String, plan: Plan) {
        self.plans
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(verification_id, plan);
    }

    fn forget(&self, verification_id: &str) {
        self.plans
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(verification_id);
    }
}

fn is_ended(state: &str) -> bool {
    matches!(state, "succeeded" | "failed")
}

/// Whether a run of a verification is a repetition of its case rather than a verifier run.
fn is_case_run(verification: &VerificationRecordRow, run: &RunRow) -> bool {
    run.command_id == verification.command_id
}

fn verify_state(state: &str) -> VerifyState {
    VerifyState::ALL
        .iter()
        .copied()
        .find(|s| s.as_str() == state)
        .unwrap_or(VerifyState::InProgress)
}

/// The refusal a verifier that no current admission covers gets, by its review state.
fn verifier_not_approved(state: Option<ReviewState>) -> Box<ProtocolError> {
    let reason = match state {
        Some(ReviewState::NeedsReview) => "changed_since_approval",
        Some(ReviewState::Rejected) => "rejected",
        _ => "never_approved",
    };
    error::error(
        "not_approved",
        "A case names a verifier that no current approval covers.",
        None,
        json!({"reason": reason}),
    )
}

/// The inputs a verification run binds: a command's, or a flow case's flow's, which the flow's
/// own gates and coordinator read.
#[derive(Debug, Clone)]
enum Held {
    Command(Bound),
    Flow(BoundVersion2),
}

/// The runs a verification asks for, each with its inputs bound.
struct Requested {
    run: VerificationRun,
    held: Held,
}

fn decision(
    shared: &Shared,
    facts: &Facts<'_>,
    run_id: &str,
    verification_id: &str,
    confirmation_id: String,
    now: i64,
    lifetime: i64,
) -> (RequestDecision, Option<Box<ProtocolError>>) {
    let decided = gates::evaluate(facts).and_then(|prepared| {
        gates::at_request(facts, &prepared.command.frontmatter.name)?;
        gates::full_disk_access(&prepared)?;
        Ok(prepared)
    });
    if let Ok(prepared) = &decided
        && !facts.proposal
    {
        crate::executor::hold_basis(shared, run_id, prepared.without_approval);
    }
    match decided {
        Err(mut refusal) => {
            refusal
                .details
                .insert("run_id".to_owned(), Value::String(run_id.to_owned()));
            refusal.details.insert(
                "verification_id".to_owned(),
                Value::String(verification_id.to_owned()),
            );
            let error_json = serde_json::to_string(&refusal).unwrap_or_default();
            (RequestDecision::Rejected { error_json }, Some(refusal))
        }
        Ok(prepared) if prepared.covered => (RequestDecision::Queued, None),
        Ok(prepared) => (
            RequestDecision::AwaitingConfirmation(NewConfirmation {
                confirmation_id,
                fingerprint: prepared.fingerprint,
                policy: if prepared.policy == overcoil_store::policy::Policy::ConfirmTarget {
                    ConfirmationPolicy::ConfirmTarget
                } else {
                    ConfirmationPolicy::Confirm
                },
                target_json: serde_json::to_string(&prepared.target)
                    .unwrap_or_else(|_| "null".to_owned()),
                created_at: now,
                expires_at: now.saturating_add(lifetime),
            }),
            None,
        ),
    }
}

/// A flow case's run decided by the flow's gates at its request: queued when its approval
/// covers it, waiting for the person's confirmation otherwise, or rejected naming the run and
/// the verification.
fn flow_decision(
    shared: &Shared,
    decided: Result<crate::flows::boundary::FlowPrepared, Box<ProtocolError>>,
    run_id: &str,
    verification_id: &str,
    confirmation_id: String,
    now: i64,
    lifetime: i64,
) -> RequestDecision {
    if let Ok(prepared) = &decided {
        crate::executor::hold_basis(shared, run_id, prepared.without_approval);
    }
    match decided {
        Err(mut refusal) => {
            refusal
                .details
                .insert("run_id".to_owned(), Value::String(run_id.to_owned()));
            refusal.details.insert(
                "verification_id".to_owned(),
                Value::String(verification_id.to_owned()),
            );
            RequestDecision::Rejected {
                error_json: serde_json::to_string(&refusal).unwrap_or_default(),
            }
        }
        Ok(prepared) if prepared.covered => RequestDecision::Queued,
        Ok(prepared) => RequestDecision::AwaitingConfirmation(crate::flows::raise(
            confirmation_id,
            &prepared.fingerprint,
            prepared.policy,
            prepared.target.as_ref(),
            now,
            lifetime,
        )),
    }
}

/// A version 2 case's inputs for its command, a flow or a work command: the case's values, a
/// `json` one as itself and a `path` one in the case folder, with a declared `dry_run` bound to
/// `true` whatever the case or the default says (`spec/results/examples.md`, dry runs). The case
/// read valid against the same declarations, so its `dry_run` rules already held.
fn version_2_inputs(
    command: &v2::Command,
    example: &Example,
    case_folder: &Path,
) -> Result<BoundVersion2, Box<ProtocolError>> {
    let params = command.frontmatter.params.clone().unwrap_or_default();
    let values = case_values_version_2(example, &params, case_folder);
    bind_with_dry_run(command, values)
}

/// A version 2 command's values bound against its declarations, with a declared `dry_run` bound
/// to `true` as every run of a verification binds it, a case's and a verifier's alike.
fn bind_with_dry_run(
    command: &v2::Command,
    mut values: BTreeMap<String, Value>,
) -> Result<BoundVersion2, Box<ProtocolError>> {
    let params = command.frontmatter.params.clone().unwrap_or_default();
    if judge::dry_run(command.frontmatter.effects, &params, None).unwrap_or(false) {
        values.insert(judge::DRY_RUN.to_owned(), Value::Bool(true));
    }
    bind::bind_version_2(&params, &values).map_err(gates::bind_error)
}

/// Holds a verification run's bound inputs for its boundary: a command's preparation, or a flow
/// case's flow inputs, which route its run to the flow's boundary.
fn hold(shared: &Shared, run_id: &str, held: &Held) {
    match held {
        Held::Command(bound) => {
            shared
                .preparations
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(run_id.to_owned(), bound.clone());
        }
        Held::Flow(bound) => {
            shared
                .flow_inputs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(run_id.to_owned(), bound.clone());
        }
    }
}

/// Drops whatever a verification run that records nothing, or was refused, holds.
fn forget(shared: &Shared, run_id: &str) {
    shared
        .preparations
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(run_id);
    shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(run_id);
}

/// `verify.request`: every repetition of the selected cases requested as a real run.
pub async fn verify_request(shared: &Arc<Shared>, caller: &Caller, request: &Request) -> Answer {
    let Some(request_id) = request.request_id.clone() else {
        return answer(Err(error::error(
            "invalid_envelope",
            "verify.request carries a request_id.",
            Some("/request_id"),
            json!({}),
        )));
    };
    let mut out = Answer {
        result: Err(error::simple("internal_error", "unset")),
        request_id: Some(request_id.clone()),
        deduplicated: Some(false),
    };
    out.result = match parse_params::<VerifyRequestParams>(&request.params) {
        Ok(params) => {
            let asked = Asked {
                caller,
                request_id: request_id.clone(),
                op: request.op.clone(),
                params_digest: digests::sha256_hex(
                    Value::Object(request.params.clone()).to_string().as_bytes(),
                ),
                command: params.command,
                cases: params.cases,
                expected: Expected::Revision(params.expected_revision),
                by_person: false,
            };
            request_inner(shared, &asked, &mut out.deduplicated).await
        }
        Err(refusal) => Err(refusal),
    };
    out
}

/// What the request was based on: the full-file revision `verify.request` names, or the
/// executable digest the person saw in the app.
enum Expected {
    Revision(Option<String>),
    Digest(String),
}

/// One request for a verification: who asks, the request it arrived as, and what it names.
struct Asked<'a> {
    caller: &'a Caller,
    request_id: String,
    op: String,
    params_digest: String,
    command: String,
    cases: Vec<String>,
    expected: Expected,
    /// Asked by the person in the app through `decision.verify_proposal`, which alone may make
    /// a proposal verification.
    by_person: bool,
}

/// `decision.verify_proposal`: the person verifies a command's saved examples on its current
/// content, in the app. When no admission in force covers that content, the verification is a
/// proposal verification: its case runs rest on this decision under the proposal basis, each
/// waiting for the person's confirmation (`spec/policy/decisions.md`). It is not deduplicated:
/// the verification's own ID is its request ID.
pub(crate) async fn verify_proposal(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let parsed: DecisionVerifyProposalParams = parse_params(params)?;
    check_revision(&parsed.executable_digest, "/params/executable_digest")?;
    let caller = Caller {
        principal: crate::session::app_principal(),
    };
    let request_id = new_id(shared, "req_")?;
    let asked = Asked {
        caller: &caller,
        request_id,
        op: DECISION_VERIFY_PROPOSAL.to_owned(),
        params_digest: digests::sha256_hex(Value::Object(params.clone()).to_string().as_bytes()),
        command: parsed.command_id,
        cases: parsed.cases,
        expected: Expected::Digest(parsed.executable_digest),
        by_person: true,
    };
    let mut deduplicated = None;
    request_inner(shared, &asked, &mut deduplicated).await
}

#[expect(
    clippy::too_many_lines,
    reason = "the request's checks, then the one transaction, in the order the contract states"
)]
async fn request_inner(
    shared: &Arc<Shared>,
    asked: &Asked<'_>,
    deduplicated: &mut Option<bool>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let caller = asked.caller;
    let request_id = asked.request_id.as_str();
    for (index, case) in asked.cases.iter().enumerate() {
        if !overcoil_engine::example::is_case_name(case) {
            return Err(error::error(
                "invalid_params",
                "A case name is 1 to 64 lowercase letters, digits and hyphens.",
                Some(&format!("/params/cases/{index}")),
                json!({}),
            ));
        }
    }
    if let Expected::Revision(Some(expected)) = &asked.expected {
        check_revision(expected, "/params/expected_revision")?;
    }
    let catalogue = shared.catalogue();
    let (entry, conflict) = resolve_identified(caller, &catalogue, &asked.command)?;
    ops::availability(&catalogue, entry, &conflict)?;
    ops::refuse_service(entry)?;
    // A flow's case plays the flow against stubs; its run is the flow's own run. A work
    // command's case runs it as a version 1 command's does, with its inputs bound as version 2
    // binds them.
    let flow = entry
        .version_2
        .as_deref()
        .filter(|_| entry.flow().is_some());
    let work = entry
        .version_2
        .as_deref()
        .filter(|command| command.kind == v2::Kind::Work);
    // One Full Disk Access check for the request: a command in a protected location is
    // refused before its examples are looked at.
    let reach = shared.reach();
    examples::readable(entry, &reach)?;
    match &asked.expected {
        Expected::Revision(Some(expected))
            if entry.full_file_revision.as_ref() != Some(expected) =>
        {
            return Err(error::error(
                "revision_conflict",
                "The command file changed since the revision this request expects.",
                Some("/params/expected_revision"),
                json!({"current_revision": entry.full_file_revision}),
            ));
        }
        Expected::Digest(expected) if entry.executable_digest.as_ref() != Some(expected) => {
            return Err(error::error(
                "revision_conflict",
                "The command changed since the version the person saw.",
                Some("/params/executable_digest"),
                json!({"current_revision": entry.full_file_revision}),
            ));
        }
        _ => {}
    }
    let command_id = entry.id.clone().unwrap_or_default();

    // The cases and the revision are read under the writer lock, so no example write is half
    // done while they are read.
    let (examples_revision, selected) = {
        let _writer = shared.writer.lock().await;
        let folder = examples::examples_dir(entry, &reach);
        let found = folder.as_deref().map(examples::cases).unwrap_or_default();
        let selected: Vec<(String, PathBuf)> = if asked.cases.is_empty() {
            found
        } else {
            let mut picked = Vec::new();
            for (index, name) in asked.cases.iter().enumerate() {
                let Some(case) = found.iter().find(|(found, _)| found == name) else {
                    return Err(error::error(
                        "not_found",
                        format!("The command has no saved example case {name}."),
                        Some(&format!("/params/cases/{index}")),
                        json!({"resource": "example"}),
                    ));
                };
                picked.push(case.clone());
            }
            picked
        };
        let mut read = Vec::new();
        for (index, (name, path)) in selected.iter().enumerate() {
            let reading = examples::read_case(&catalogue, entry, path);
            let Some(example) = reading.example else {
                let mut refusal = error::error(
                    "invalid_params",
                    format!("The saved example case {name} isn\u{2019}t valid."),
                    Some(&format!("/params/cases/{index}")),
                    json!({}),
                );
                refusal.diagnostics = examples::wire(&reading.diagnostics);
                return Err(refusal);
            };
            read.push((name.clone(), path.clone(), example));
        }
        (crate::catalogue::examples_revision(entry, &reach), read)
    };
    // What the cases' stubs of `flow` steps were checked against, read once with them.
    let sub_flows = flow
        .map(|flow| examples::sub_flow_outputs(&catalogue, flow))
        .unwrap_or_default();
    let (Some(examples_revision), false) = (examples_revision, selected.is_empty()) else {
        return Err(error::error(
            "not_found",
            "The command has no saved example case.",
            Some("/params/command"),
            json!({"resource": "example"}),
        ));
    };

    // Every verifier a case names must be approved now; its run passes every gate again.
    let (chain_records, notes, archived, pins_changed) = ops::review_facts(shared).await?;
    let chain = ChainView::new(&chain_records);
    // Only the person's decision makes a proposal verification, and only for content the
    // admission in force doesn't cover; every other verification rests on that admission. A
    // flow's always does, since its boundary captures the children its admission pins.
    let proposal = asked.by_person
        && flow.is_none()
        && !chain
            .admission_in_force(&command_id)
            .is_some_and(|admission| {
                Some(&admission.payload.executable_digest) == entry.executable_digest.as_ref()
                    && Some(&admission.payload.schema_digest) == entry.schema_digest.as_ref()
                    && admission.payload.root == entry.root.root_id
            });
    for (_, _, example) in &selected {
        let Some(verifier) = &example.verifier else {
            continue;
        };
        let state = match catalogue.by_id(verifier).as_slice() {
            [verifier_entry] => {
                ops::review(&chain, &notes, &archived, &pins_changed, verifier_entry).0
            }
            _ => None,
        };
        if state != Some(ReviewState::Approved) {
            return Err(verifier_not_approved(state));
        }
    }

    let declarations = entry
        .command
        .as_ref()
        .and_then(|c| c.frontmatter.params.clone())
        .unwrap_or_default();
    let agent_routine = ops::process_command(entry)
        .map(|c| findings::is_agent_routine(&entry.bytes, &c))
        .transpose()
        .map_err(|e| internal(e.to_string()))?
        .unwrap_or(false);
    let verification_id = new_id(shared, "ver_")?;
    let mut requested = Vec::new();
    for (name, path, example) in &selected {
        let held = match (flow, work) {
            (Some(flow), _) => Held::Flow(version_2_inputs(flow, example, path)?),
            (None, Some(work)) => Held::Command(crate::flows::inputs::as_bound(&version_2_inputs(
                work, example, path,
            )?)),
            (None, None) => {
                let values = case_values(example, &declarations, path);
                Held::Command(bind::bind(&declarations, &values).map_err(gates::bind_error)?)
            }
        };
        let inputs_json = match &held {
            Held::Command(bound) => gates::masked_inputs(bound),
            Held::Flow(bound) => gates::masked_inputs(&crate::flows::inputs::as_bound(bound)),
        };
        let inputs_json = serde_json::to_string(&inputs_json).unwrap_or_default();
        for repetition in 1..=judge::effective_repeat(example.repeat, agent_routine) {
            requested.push(Requested {
                run: VerificationRun {
                    run_id: new_id(shared, "run_")?,
                    command_id: command_id.clone(),
                    root_id: entry.root.root_id.clone(),
                    path: entry.path.clone(),
                    name: entry.name.clone().unwrap_or_default(),
                    title: entry.title.clone(),
                    case: name.clone(),
                    repetition: u64::from(repetition),
                    full_file_revision: entry.full_file_revision.clone().unwrap_or_default(),
                    executable_digest: entry.executable_digest.clone().unwrap_or_default(),
                    schema_digest: entry.schema_digest.clone().unwrap_or_default(),
                    inputs_json: inputs_json.clone(),
                    flow: flow.is_some(),
                },
                held: held.clone(),
            });
        }
    }
    let now = shared.now_ms();
    let submission = overcoil_store::runs::Request {
        principal_id: caller.principal.principal_id.clone(),
        request_id: request_id.to_owned(),
        op: asked.op.clone(),
        params_digest: asked.params_digest.clone(),
        submitted_at: now,
    };
    let new = NewVerification {
        verification_id: verification_id.clone(),
        command_id: command_id.clone(),
        principal_id: caller.principal.principal_id.clone(),
        request_id: request_id.to_owned(),
        started_at: now,
        full_file_revision: entry.full_file_revision.clone().unwrap_or_default(),
        executable_digest: entry.executable_digest.clone().unwrap_or_default(),
        examples_revision: examples_revision.clone(),
        proposal,
    };
    for one in &requested {
        hold(shared, &one.run.run_id, &one.held);
    }
    let runs: Vec<VerificationRun> = requested.iter().map(|one| one.run.clone()).collect();
    let bounds: HashMap<String, Held> = requested
        .into_iter()
        .map(|one| (one.run.run_id, one.held))
        .collect();
    let decide_with = Arc::clone(shared);
    let decide_catalogue = Arc::clone(&catalogue);
    let index = catalogue
        .entries
        .iter()
        .position(|e| std::ptr::eq(e, entry))
        .unwrap_or(0);
    let principal_id = caller.principal.principal_id.clone();
    let id = verification_id.clone();
    let run_list = runs.clone();
    // A case run's confirmation waits as a run of the command the case verifies.
    let lifetime = crate::presence_settings::lifetime_read(
        shared,
        command_id.clone(),
        Some(caller.principal.principal_id.clone()),
    )
    .await;
    let outcome = shared
        .with_store(move |store| {
            // A drain answered before this hold on the store records nothing, as for a run
            // request: `decision.drain` sets its flag in a hold of its own, so the verification
            // either commits before the drain's answer or is refused
            // (`spec/policy/decisions.md`, draining).
            if decide_with.is_draining() {
                return Ok(None);
            }
            confirmations::settle(&decide_with, store, now)?;
            let shared = &decide_with;
            let entry = &decide_catalogue.entries[index];
            if !proposal {
                crate::unapproved::store_presets(shared, store, &decide_catalogue, entry, now)?;
            }
            store
                .request_verification(&submission, &new, &run_list, |facts, run| {
                    let confirmation_id = new_id(shared, "cfm_").unwrap_or_default();
                    let bound = match bounds.get(&run.run_id) {
                        Some(Held::Command(bound)) => bound,
                        Some(Held::Flow(bound)) => {
                            let composition = Composition::from_catalogue(&decide_catalogue);
                            let decided = crate::flows::request::at_request(
                                shared,
                                &decide_catalogue,
                                &composition,
                                entry,
                                facts,
                                &principal_id,
                                bound,
                                &run.command_id,
                            );
                            return flow_decision(
                                shared,
                                decided,
                                &run.run_id,
                                &id,
                                confirmation_id,
                                now,
                                lifetime,
                            );
                        }
                        None => {
                            return RequestDecision::Rejected {
                                error_json: "{}".to_owned(),
                            };
                        }
                    };
                    let run_dir = shared.paths.run_dir_of(&run.run_id);
                    let gate_facts = Facts {
                        entry,
                        conflict: &[entry],
                        records: &facts.records,
                        integrity: facts.integrity,
                        principal_id: &principal_id,
                        schedule_id: None,
                        bound,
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
                        proposal,
                        step: None,
                        run_dir: Some(&run_dir),
                        // A case run checks no more than a run of the command does, so one that
                        // needs no approval is verified without approval, under the same
                        // conditions (`spec/results/verification.md`).
                        unapproved: crate::executor::unapproved(
                            shared,
                            &facts.exported,
                            &facts.keyed,
                            &facts.declined,
                        ),
                    };
                    decision(
                        shared,
                        &gate_facts,
                        &run.run_id,
                        &id,
                        confirmation_id,
                        now,
                        lifetime,
                    )
                    .0
                })
                .map(Some)
        })
        .await
        .map_err(internal)?;
    let forget_runs = |ids: &mut dyn Iterator<Item = &String>| {
        for id in ids {
            forget(shared, id);
        }
    };
    let Some(outcome) = outcome.map_err(|e| internal(e.to_string()))? else {
        forget_runs(&mut runs.iter().map(|run| &run.run_id));
        return Err(crate::session::draining());
    };
    match outcome {
        VerificationOutcome::Conflict { op } => {
            forget_runs(&mut runs.iter().map(|run| &run.run_id));
            Err(error::error(
                "request_id_conflict",
                "This request ID was used with different parameters.",
                Some("/request_id"),
                json!({"op": op}),
            ))
        }
        VerificationOutcome::Replayed(earlier) => {
            forget_runs(&mut runs.iter().map(|run| &run.run_id));
            *deduplicated = Some(true);
            if let Some(rejection) = &earlier.rejection_json {
                return Err(serde_json::from_str(rejection).unwrap_or_else(|_| {
                    error::simple("internal_error", "The earlier rejection could not be read.")
                }));
            }
            let earlier_id = earlier.verification_id.clone();
            let rows = shared
                .with_store(move |store| store.verification_runs(&earlier_id))
                .await
                .map_err(internal)?
                .map_err(|e| internal(e.to_string()))?;
            to_map(&VerifyRequestResult {
                verification_id: earlier.verification_id.clone(),
                command_id: earlier.command_id.clone(),
                full_file_revision: earlier.full_file_revision.clone(),
                examples_revision: earlier.examples_revision.clone(),
                state: VerifyState::InProgress,
                runs: rows
                    .iter()
                    .filter(|row| is_case_run(&earlier, row))
                    .map(|row| VerifyRun {
                        case: row.verification_case.clone().unwrap_or_default(),
                        repetition: row.verification_repetition.unwrap_or(1),
                        run_id: row.run_id.clone(),
                        state: ops::run_state(&row.state),
                    })
                    .collect(),
            })
        }
        VerificationOutcome::Created {
            states,
            rejection_json,
        } => {
            forget_runs(
                &mut runs
                    .iter()
                    .zip(&states)
                    .filter(|(_, state)| *state == "rejected")
                    .map(|(run, _)| &run.run_id),
            );
            if let Some(rejection) = rejection_json {
                return Err(serde_json::from_str(&rejection).unwrap_or_else(|_| {
                    error::simple("internal_error", "The rejection could not be read.")
                }));
            }
            shared.verifications.hold(
                verification_id.clone(),
                Plan {
                    cases: selected
                        .iter()
                        .map(|(name, _, example)| (name.clone(), example.clone()))
                        .collect(),
                    folders: selected
                        .iter()
                        .map(|(name, path, _)| (name.clone(), path.clone()))
                        .collect(),
                    sub_flows,
                },
            );
            // The person is asked in the app, once for the verification; each run's own
            // confirmation is answered there (decision 0009).
            if let Some((run, _)) = runs
                .iter()
                .zip(&states)
                .find(|(_, state)| *state == "awaiting_confirmation")
            {
                shared
                    .post_waiting_run(
                        &run.run_id,
                        entry
                            .title
                            .as_deref()
                            .or(entry.name.as_deref())
                            .unwrap_or(&entry.path),
                    )
                    .await;
            }
            shared.executor.notify_one();
            to_map(&VerifyRequestResult {
                verification_id,
                command_id,
                full_file_revision: entry.full_file_revision.clone().unwrap_or_default(),
                examples_revision,
                state: VerifyState::InProgress,
                runs: runs
                    .iter()
                    .zip(states)
                    .map(|(run, state)| VerifyRun {
                        case: run.case.clone(),
                        repetition: run.repetition,
                        run_id: run.run_id.clone(),
                        state: ops::run_state(&state),
                    })
                    .collect(),
            })
        }
    }
}

/// `verify.status`: where a verification stands, with its record once it has one.
pub async fn verify_status(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(status_inner(shared, caller, params).await)
}

fn verification_not_found() -> Box<ProtocolError> {
    error::error(
        "not_found",
        "No verification this client may read has that ID.",
        Some("/params/verification_id"),
        json!({"resource": "verification"}),
    )
}

async fn status_inner(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: VerifyStatusParams = parse_params(params)?;
    let id = params.verification_id.clone();
    let (row, runs) = shared
        .with_store(move |store| {
            let row = store.verification(&id)?;
            let runs = store.verification_runs(&id)?;
            Ok::<_, overcoil_store::chain::StoreError>((row, runs))
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let Some(row) = row else {
        return Err(verification_not_found());
    };
    let observes_all = caller.has(overcoil_protocol::ops::Capability::RunsObserveAll);
    if !observes_all && row.principal_id != caller.principal.principal_id {
        return Err(verification_not_found());
    }
    let record: Option<VerificationRecord> = row
        .record_json
        .as_deref()
        .and_then(|json| serde_json::from_str(json).ok());
    let mut cases: Vec<VerifyCase> = Vec::new();
    for run in runs.iter().filter(|run| is_case_run(&row, run)) {
        let case = run.verification_case.clone().unwrap_or_default();
        let judged = record.as_ref().and_then(|record| {
            record
                .cases
                .iter()
                .find(|c| c.case == case)
                .and_then(|c| c.repetitions.iter().find(|r| r.run_id == run.run_id))
                .and_then(|r| r.passed)
        });
        let repetition = VerifyRepetition {
            run_id: run.run_id.clone(),
            state: ops::run_state(&run.state),
            passed: judged,
        };
        match cases.iter_mut().find(|c| c.case == case) {
            Some(existing) => existing.repetitions.push(repetition),
            None => cases.push(VerifyCase {
                case: case.clone(),
                passed: record
                    .as_ref()
                    .and_then(|record| record.cases.iter().find(|c| c.case == case))
                    .and_then(|c| c.passed),
                repetitions: vec![repetition],
            }),
        }
    }
    let record_map = row
        .record_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<Map<String, Value>>(json).ok());
    to_map(&VerifyStatusResult {
        verification_id: row.verification_id.clone(),
        command_id: row.command_id.clone(),
        executable_digest: row.executable_digest.clone(),
        examples_revision: row.examples_revision.clone(),
        state: verify_state(&row.state),
        cases,
        record: record_map,
        rejection: row
            .rejection_json
            .as_deref()
            .and_then(|json| serde_json::from_str(json).ok()),
    })
}

/// What `example.list` reports for a command: the current executable digest and examples
/// revision first, then every other pair a completed verification ran against, newest first.
/// A pair's status is its newest completed record's; for the current pair, only a record that
/// is still current counts, so a changed verifier makes it unverified.
pub(crate) async fn statuses(
    shared: &Arc<Shared>,
    catalogue: &Catalogue,
    entry: &Entry,
    examples_revision: Option<&str>,
) -> Result<Vec<ExampleVerification>, Box<ProtocolError>> {
    let command_id = entry.id.clone().unwrap_or_default();
    let rows = shared
        .with_store(move |store| store.verifications_of(&command_id))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let completed: Vec<&VerificationRecordRow> = rows
        .iter()
        .filter(|row| matches!(row.state.as_str(), "passed" | "failed" | "incomplete"))
        .collect();
    let mut out = Vec::new();
    let current_digest = entry.executable_digest.clone();
    if let (Some(digest), Some(revision)) = (&current_digest, examples_revision) {
        let (status, verification_id) = current_status(catalogue, &rows, digest, revision);
        out.push(examples::line(digest, revision, status, verification_id));
    }
    for row in completed {
        let seen = out.iter().any(|line| {
            line.executable_digest == row.executable_digest
                && line.examples_revision == row.examples_revision
        });
        if !seen {
            out.push(examples::line(
                &row.executable_digest,
                &row.examples_revision,
                examples::status_of(&row.state),
                Some(row.verification_id.clone()),
            ));
        }
    }
    Ok(out)
}

/// The status of one executable digest and examples revision as `example.list` reports it for
/// the current pair: the newest completed record for the pair whose verifiers are all still
/// current, or unverified with no record. `rows` come newest first.
pub(crate) fn current_status(
    catalogue: &Catalogue,
    rows: &[VerificationRecordRow],
    executable_digest: &str,
    examples_revision: &str,
) -> (VerificationStatus, Option<String>) {
    rows.iter()
        .filter(|row| matches!(row.state.as_str(), "passed" | "failed" | "incomplete"))
        .find(|row| {
            row.executable_digest == executable_digest
                && row.examples_revision == examples_revision
                && verifiers_current(catalogue, row)
        })
        .map_or((VerificationStatus::Unverified, None), |row| {
            (
                examples::status_of(&row.state),
                Some(row.verification_id.clone()),
            )
        })
}

/// Whether every verifier a completed record names still has the executable digest it names.
fn verifiers_current(catalogue: &Catalogue, row: &VerificationRecordRow) -> bool {
    let Some(record) = row
        .record_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<VerificationRecord>(json).ok())
    else {
        return false;
    };
    record
        .cases
        .iter()
        .flat_map(|case| &case.repetitions)
        .filter_map(|repetition| repetition.verifier.as_ref())
        .all(|verifier| {
            catalogue.by_id(&verifier.command_id).iter().any(|entry| {
                entry.executable_digest.as_deref() == Some(&verifier.executable_digest)
            })
        })
}

/// Requests the verifier runs that ended repetitions need and writes the record of every
/// verification whose runs have all ended. The executor calls it after each attempt, and the
/// runtime once at startup, after recovery.
pub async fn sweep(shared: &Arc<Shared>) {
    let _progress = shared.verifications.progress.lock().await;
    let Ok(Ok(open)) = shared
        .with_store(|store| store.verifications_in_progress())
        .await
    else {
        return;
    };
    for verification in open {
        if let Err(error) = advance(shared, &verification).await {
            eprintln!(
                "overcoil-runtime: advancing verification {} failed: {error}",
                verification.verification_id
            );
            shared.log.failed(crate::runtime_log::Failure::Dispatch(
                crate::runtime_log::DispatchWork::Verification,
            ));
        }
    }
}

async fn runs_of(shared: &Arc<Shared>, verification_id: &str) -> Result<Vec<RunRow>, String> {
    let id = verification_id.to_owned();
    shared
        .with_store(move |store| store.verification_runs(&id))
        .await?
        .map_err(|e| e.to_string())
}

async fn advance(shared: &Arc<Shared>, verification: &VerificationRecordRow) -> Result<(), String> {
    let mut runs = runs_of(shared, &verification.verification_id).await?;
    if let Some(plan) = shared.verifications.plan(&verification.verification_id) {
        let mut requested = false;
        for run in runs.iter().filter(|run| is_case_run(verification, run)) {
            if !is_ended(&run.state) {
                continue;
            }
            let case = run.verification_case.clone().unwrap_or_default();
            let Some(verifier) = plan.cases.get(&case).and_then(|e| e.verifier.clone()) else {
                continue;
            };
            let has_verifier = runs.iter().any(|other| {
                !is_case_run(verification, other)
                    && other.verification_case == run.verification_case
                    && other.verification_repetition == run.verification_repetition
            });
            if !has_verifier {
                request_verifier(shared, verification, run, &verifier).await?;
                requested = true;
            }
        }
        if requested {
            shared.executor.notify_one();
            runs = runs_of(shared, &verification.verification_id).await?;
        }
    }
    if runs.iter().any(|run| !is_terminal(&run.state)) {
        return Ok(());
    }
    settle(shared, verification, &runs).await
}

/// Requests the verifier's run for one repetition: its declared defaults as inputs, every gate
/// judged against the verification's principal.
async fn request_verifier(
    shared: &Arc<Shared>,
    verification: &VerificationRecordRow,
    checked: &RunRow,
    verifier_id: &str,
) -> Result<(), String> {
    let catalogue = shared.catalogue();
    let entries = catalogue.by_id(verifier_id);
    let [entry] = entries.as_slice() else {
        // No single file holds the verifier now, so no run of it can be judged; the repetition
        // stays unevaluated.
        return Ok(());
    };
    // A case supplies no inputs to its verifier, so every one is its default, with a declared
    // `dry_run` bound to `true` for a version 2 command.
    let bound = match (&entry.command, entry.version_2.as_deref()) {
        (Some(command), _) => {
            let declarations = command.frontmatter.params.clone().unwrap_or_default();
            if !verifier_declarations_usable(&declarations) {
                return Ok(());
            }
            bind::bind(&declarations, &BTreeMap::new()).ok()
        }
        (None, Some(command)) if verifier_version_2_usable(command) => {
            bind_with_dry_run(command, BTreeMap::new())
                .ok()
                .map(|bound| crate::flows::inputs::as_bound(&bound))
        }
        _ => None,
    };
    let Some(bound) = bound else {
        return Ok(());
    };
    let run_id = new_id(shared, "run_").map_err(|e| e.message)?;
    let lifetime =
        crate::presence_settings::lifetime_read(shared, verifier_id.to_owned(), None).await;
    let run = VerificationRun {
        run_id: run_id.clone(),
        command_id: verifier_id.to_owned(),
        root_id: entry.root.root_id.clone(),
        path: entry.path.clone(),
        name: entry.name.clone().unwrap_or_default(),
        title: entry.title.clone(),
        case: checked.verification_case.clone().unwrap_or_default(),
        repetition: checked.verification_repetition.unwrap_or(1),
        full_file_revision: entry.full_file_revision.clone().unwrap_or_default(),
        executable_digest: entry.executable_digest.clone().unwrap_or_default(),
        schema_digest: entry.schema_digest.clone().unwrap_or_default(),
        inputs_json: serde_json::to_string(&gates::masked_inputs(&bound)).unwrap_or_default(),
        flow: false,
    };
    shared
        .preparations
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(run_id.clone(), bound.clone());
    let now = shared.now_ms();
    let decide_with = Arc::clone(shared);
    let decide_catalogue = Arc::clone(&catalogue);
    let index = catalogue
        .entries
        .iter()
        .position(|e| std::ptr::eq(e, *entry))
        .unwrap_or(0);
    let verification_id = verification.verification_id.clone();
    let principal_id = verification.principal_id.clone();
    let recorded = shared
        .with_store(move |store| {
            let shared = &decide_with;
            let entry = &decide_catalogue.entries[index];
            store.request_verifier_run(&verification_id, &run, now, |facts, run| {
                let confirmation_id = new_id(shared, "cfm_").unwrap_or_default();
                let run_dir = shared.paths.run_dir_of(&run.run_id);
                let gate_facts = Facts {
                    entry,
                    conflict: &[entry],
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
                    unapproved: None,
                };
                decision(
                    shared,
                    &gate_facts,
                    &run.run_id,
                    &verification_id,
                    confirmation_id,
                    now,
                    lifetime,
                )
                .0
            })
        })
        .await?
        .map_err(|e| e.to_string())?;
    if !matches!(recorded, Some((ref state, _)) if state != "rejected") {
        shared
            .preparations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run_id);
    }
    Ok(())
}

/// The cases a verification's record judges: the ones it requested, or, after a restart, the
/// folder's cases read again when the folder still has the revision the verification ran
/// against. None when neither is available.
fn plan_for(shared: &Shared, verification: &VerificationRecordRow) -> Option<Plan> {
    let reach = shared.reach();
    if let Some(plan) = shared.verifications.plan(&verification.verification_id) {
        return Some(plan);
    }
    let catalogue = shared.catalogue();
    let entries = catalogue.by_id(&verification.command_id);
    let [entry] = entries.as_slice() else {
        return None;
    };
    if crate::catalogue::examples_revision(entry, &reach).as_deref()
        != Some(verification.examples_revision.as_str())
    {
        return None;
    }
    let folder = examples::examples_dir(entry, &reach)?;
    let mut cases = BTreeMap::new();
    let mut folders = BTreeMap::new();
    for (name, path) in examples::cases(&folder) {
        if let Some(example) = examples::read_case(&catalogue, entry, &path).example {
            cases.insert(name.clone(), example);
            folders.insert(name, path);
        }
    }
    let sub_flows = entry
        .version_2
        .as_deref()
        .filter(|_| entry.flow().is_some())
        .map(|flow| examples::sub_flow_outputs(&catalogue, flow))
        .unwrap_or_default();
    Some(Plan {
        cases,
        folders,
        sub_flows,
    })
}

/// The case a flow case's run plays, with its folder: the case and the folder its verification
/// read it from, held for the verification's life, so a later change to the flow's file, its
/// examples or Full Disk Access doesn't reach a run already playing. After a restart they are
/// read again as [`plan_for`] reads them; none when the folder no longer has the revision the
/// verification ran against.
pub(crate) async fn case_of(
    shared: &Arc<Shared>,
    run: &RunRow,
) -> Option<crate::flows::play::Play> {
    let verification_id = run.verification_id.clone()?;
    let case = run.verification_case.clone()?;
    let plan = match shared.verifications.plan(&verification_id) {
        Some(plan) => plan,
        None => {
            let id = verification_id.clone();
            let row = shared
                .with_store(move |store| store.verification(&id))
                .await
                .ok()?
                .ok()??;
            let plan = plan_for(shared, &row)?;
            shared.verifications.hold(verification_id, plan.clone());
            plan
        }
    };
    let example = plan.cases.get(&case)?.clone();
    let case_dir = plan.folders.get(&case)?.clone();
    Some(crate::flows::play::Play {
        example,
        case_dir,
        sub_flows: plan.sub_flows,
    })
}

/// The document an assertion names for one run: its normalized result, or one admitted
/// artifact still kept, read as `spec/results/examples.md` requires.
fn document(
    shared: &Shared,
    run: &RunRow,
    artifact: Option<&str>,
    result: Option<&Value>,
) -> Option<Value> {
    let Some(name) = artifact else {
        return result.cloned();
    };
    let store = shared.store.lock().unwrap_or_else(PoisonError::into_inner);
    let record = store.artifact(&run.run_id, name).ok()??;
    drop(store);
    if record.removed_at.is_some() || record.size_bytes > MAX_RESULT_BYTES as u64 {
        return None;
    }
    let file = crate::artifacts::open_admitted(&shared.paths.run_dir_of(&run.run_id), name)?;
    let mut bytes = Vec::new();
    file.take(record.size_bytes).read_to_end(&mut bytes).ok()?;
    judge::read_document(&bytes)
}

/// The errors reading a run's result file reported, as its stored result holds them.
fn result_errors(
    shared: &Shared,
    run_id: &str,
) -> Vec<overcoil_engine::diagnostic::ResultsDiagnostic> {
    let store = shared.store.lock().unwrap_or_else(PoisonError::into_inner);
    let Ok(Some(stored)) = store.run_result(run_id) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<overcoil_engine::diagnostic::ResultsDiagnostic>>(
        &stored.diagnostics_json,
    )
    .unwrap_or_default()
    .into_iter()
    .filter(|found| found.severity == Severity::Error)
    .collect()
}

fn stored_result(shared: &Shared, run_id: &str) -> Option<Value> {
    let store = shared.store.lock().unwrap_or_else(PoisonError::into_inner);
    let stored = store.run_result(run_id).ok()??;
    let json = stored.result_json?;
    serde_json::from_str::<Value>(&json)
        .ok()
        .filter(|value| !value.is_null())
}

/// Judges every repetition from what its runs left and writes the record, once.
async fn settle(
    shared: &Arc<Shared>,
    verification: &VerificationRecordRow,
    runs: &[RunRow],
) -> Result<(), String> {
    let record = {
        let shared_ref: &Shared = shared;
        let plan = plan_for(shared_ref, verification);
        let mut cases: Vec<VerifiedCase> = Vec::new();
        for run in runs.iter().filter(|run| is_case_run(verification, run)) {
            let case = run.verification_case.clone().unwrap_or_default();
            let example = plan.as_ref().and_then(|plan| plan.cases.get(&case));
            let verifier_run = runs.iter().find(|other| {
                !is_case_run(verification, other)
                    && other.verification_case == run.verification_case
                    && other.verification_repetition == run.verification_repetition
            });
            let repetition = judge_repetition(shared_ref, run, example, verifier_run);
            match cases.iter_mut().find(|c| c.case == case) {
                Some(existing) => existing.repetitions.push(repetition),
                None => cases.push(VerifiedCase {
                    case,
                    passed: None,
                    repetitions: vec![repetition],
                }),
            }
        }
        for case in &mut cases {
            case.passed = judge::aggregate(case.repetitions.iter().map(|r| r.passed));
        }
        let state = match judge::aggregate(cases.iter().map(|c| c.passed)) {
            Some(true) => VerificationState::Passed,
            Some(false) => VerificationState::Failed,
            None => VerificationState::Incomplete,
        };
        VerificationRecord {
            overcoil_verification: VERIFICATION_VERSION,
            verification_id: verification.verification_id.clone(),
            command_id: verification.command_id.clone(),
            full_file_revision: verification.full_file_revision.clone(),
            executable_digest: verification.executable_digest.clone(),
            examples_revision: verification.examples_revision.clone(),
            started_at: to_time(verification.started_at),
            completed_at: to_time(shared.now_ms()),
            state,
            cases,
        }
    };
    let json = serde_json::to_string(&record).map_err(|e| e.to_string())?;
    let id = verification.verification_id.clone();
    let state = record.state.as_str().to_owned();
    let at = shared.now_ms();
    shared
        .with_store(move |store| store.complete_verification(&id, &state, at, &json))
        .await?
        .map_err(|e| e.to_string())?;
    shared.verifications.forget(&verification.verification_id);
    Ok(())
}

fn judge_repetition(
    shared: &Shared,
    run: &RunRow,
    example: Option<&Example>,
    verifier_run: Option<&RunRow>,
) -> Repetition {
    let ended = is_ended(&run.state);
    let mut diagnostics = Vec::new();
    let assertions: Vec<AssertionOutcome> = match (ended, example) {
        (true, Some(example)) => {
            let result = stored_result(shared, &run.run_id);
            example
                .expect
                .iter()
                .map(|assertion| {
                    let document =
                        document(shared, run, assertion.artifact.as_deref(), result.as_ref());
                    let verdict = judge::evaluate(assertion, document.as_ref());
                    AssertionOutcome {
                        check: assertion.check,
                        path: assertion.path.clone(),
                        artifact: assertion.artifact.clone(),
                        passed: verdict.passed,
                        reason: verdict.reason,
                    }
                })
                .collect()
        }
        _ => Vec::new(),
    };
    // An assertion that couldn't read the result file says why in the repetition: the errors
    // reading it reported, such as a result file the run never wrote.
    if assertions.iter().any(|assertion| {
        assertion.artifact.is_none()
            && assertion.reason == Some(AssertionFailure::DocumentUnreadable)
    }) {
        for found in result_errors(shared, &run.run_id) {
            if !diagnostics.contains(&found) {
                diagnostics.push(found);
            }
        }
    }
    // A flow case's run the play stopped at an item its stub's list doesn't cover.
    if let Some(example) = example.filter(|_| crate::flows::play::is_flow_case(run)) {
        let store = shared.store.lock().unwrap_or_else(PoisonError::into_inner);
        let instances = store.flow_instances(&run.run_id).unwrap_or_default();
        // The block the run played, which its boundary captured; without it, `short_lists`
        // counts each item by its first index.
        let plan = store
            .revision_source(&run.command_id, &run.full_file_revision)
            .ok()
            .flatten()
            .flatten()
            .and_then(|bytes| crate::flows::parse_plan(&bytes))
            .map(|(plan, _)| plan)
            .unwrap_or_default();
        drop(store);
        diagnostics.extend(crate::flows::play::short_lists(
            example, run, &plan, &instances,
        ));
    }
    let inputs_too_large =
        verifier_run.is_some_and(|v| v.spawn_error.as_deref() == Some(VERIFY_INPUT_TOO_LARGE));
    if inputs_too_large {
        diagnostics.push(overcoil_engine::diagnostic::ResultsDiagnostic {
            code: ResultsDiagnosticCode::VerifyInputTooLarge,
            severity: Severity::Error,
            field: None,
            message: Some(
                ResultsDiagnosticCode::VerifyInputTooLarge
                    .message()
                    .to_owned(),
            ),
        });
    }
    let verifier = verifier_run.filter(|_| !inputs_too_large).map(|v| {
        let status = v.result_status.as_deref().and_then(|s| {
            overcoil_engine::result::ResultStatus::ALL
                .iter()
                .copied()
                .find(|x| x.as_str() == s)
        });
        let facts = VerifierFacts {
            ended: is_ended(&v.state),
            succeeded: v.state == "succeeded",
            status,
        };
        (
            facts,
            VerifierOutcome {
                command_id: v.command_id.clone(),
                executable_digest: v.executable_digest.clone(),
                run_id: v.run_id.clone(),
                state: ops::run_state(&v.state),
                status,
                passed: facts.passed(),
            },
        )
    });
    // A case that names a verifier whose run never happened was never fully judged.
    let verifier_missing = example.is_some_and(|e| e.verifier.is_some()) && verifier_run.is_none();
    let passed = if example.is_none() || (verifier_missing && ended) {
        // Without the case, or without the verifier it names, nothing but a failed assertion
        // could be judged, and without the case there is none.
        if assertions.iter().any(|a| !a.passed) {
            Some(false)
        } else {
            None
        }
    } else {
        judge::repetition(&RepetitionFacts {
            ended,
            assertions: assertions.iter().map(|a| a.passed).collect(),
            verifier: verifier.as_ref().map(|(facts, _)| *facts),
            inputs_too_large,
        })
    };
    Repetition {
        run_id: run.run_id.clone(),
        state: ops::run_state(&run.state),
        passed,
        assertions,
        verifier: verifier.map(|(_, outcome)| outcome),
        diagnostics,
    }
}

/// Whether a run of a verification is a verifier run: its command is not the one verified.
pub(crate) fn is_verifier_run(shared: &Shared, run: &RunRow) -> bool {
    let Some(verification_id) = run.verification_id.as_deref() else {
        return false;
    };
    let store = shared.store.lock().unwrap_or_else(PoisonError::into_inner);
    matches!(
        store.verification(verification_id),
        Ok(Some(verification)) if !is_case_run(&verification, run)
    )
}

/// The copies a verifier run receives, made in its own run directory before it starts
/// (`spec/results/run-directories.md`, Verifier inputs): the checked run's normalized result,
/// its kept artifacts and the case folder, regular files only and at most
/// [`VERIFY_INPUT_BOUND`] bytes in all. Returns the three paths, or [`VERIFY_INPUT_TOO_LARGE`]
/// when the bound was passed, with nothing left copied.
pub(crate) fn copy_verifier_inputs(
    shared: &Shared,
    verifier_run: &RunRow,
    run_dir: &Path,
) -> Result<overcoil_engine::environment::VerifyBindings, String> {
    let verify = run_dir.join("verify");
    let bindings = overcoil_engine::environment::VerifyBindings {
        result: verify.join("result.json"),
        artifact_dir: verify.join("artifacts"),
        case_dir: verify.join("case"),
    };
    let verification_id = verifier_run.verification_id.clone().unwrap_or_default();
    let (checked, case_dir) = {
        let store = shared.store.lock().unwrap_or_else(PoisonError::into_inner);
        let verification = store
            .verification(&verification_id)
            .map_err(|e| e.to_string())?
            .ok_or("the verification is gone")?;
        let runs = store
            .verification_runs(&verification_id)
            .map_err(|e| e.to_string())?;
        drop(store);
        let checked = runs
            .into_iter()
            .find(|run| {
                is_case_run(&verification, run)
                    && run.verification_case == verifier_run.verification_case
                    && run.verification_repetition == verifier_run.verification_repetition
            })
            .ok_or("the checked run is gone")?;
        let catalogue = shared.catalogue();
        let case_dir = match catalogue.by_id(&verification.command_id).as_slice() {
            [entry] => examples::examples_dir(entry, &shared.reach())
                .map(|folder| folder.join(checked.verification_case.clone().unwrap_or_default())),
            _ => None,
        };
        (checked, case_dir)
    };
    let mut budget = VERIFY_INPUT_BOUND;
    let copied = (|| -> Result<(), String> {
        for dir in [&verify, &bindings.artifact_dir, &bindings.case_dir] {
            private_dir(dir).map_err(|e| e.to_string())?;
        }
        if let Some(result) = stored_result(shared, &checked.run_id) {
            let bytes = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
            spend(&mut budget, bytes.len() as u64)?;
            fs::write(&bindings.result, bytes).map_err(|e| e.to_string())?;
        }
        let artifacts = shared.paths.run_dir_of(&checked.run_id).join("artifacts");
        copy_tree(&artifacts, &bindings.artifact_dir, &mut budget)?;
        if let Some(case_dir) = &case_dir {
            copy_tree(case_dir, &bindings.case_dir, &mut budget)?;
        }
        Ok(())
    })();
    match copied {
        Ok(()) => Ok(bindings),
        Err(reason) => {
            let _ = fs::remove_dir_all(&verify);
            Err(reason)
        }
    }
}

fn spend(budget: &mut u64, bytes: u64) -> Result<(), String> {
    *budget = budget
        .checked_sub(bytes)
        .ok_or_else(|| VERIFY_INPUT_TOO_LARGE.to_owned())?;
    Ok(())
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
    {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}

/// Copies every regular file below `from` into `to`, keeping relative paths, following no
/// link and recreating none; a `from` that is not a real directory copies nothing.
fn copy_tree(from: &Path, to: &Path, budget: &mut u64) -> Result<(), String> {
    let is_dir =
        fs::symlink_metadata(from).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
    if !is_dir {
        return Ok(());
    }
    for (relative, path) in examples::case_files(from) {
        let Ok(file) = crate::platform::open_no_follow(&path) else {
            continue;
        };
        let Ok(meta) = file.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        spend(budget, meta.len())?;
        let target = relative
            .split('/')
            .fold(to.to_path_buf(), |path, segment| path.join(segment));
        if let Some(parent) = target.parent() {
            private_dir(parent).map_err(|e| e.to_string())?;
        }
        let mut bytes = Vec::new();
        file.take(meta.len())
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        fs::write(&target, bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_names_are_not_cases() {
        assert!(examples::is_staging_name(
            ".known-error.0123456789abcdef.overcoil-case"
        ));
        assert!(!overcoil_engine::example::is_case_name(
            ".known-error.0123456789abcdef.overcoil-case"
        ));
        assert!(!examples::is_staging_name(
            ".Known.0123456789abcdef.overcoil-case"
        ));
        assert!(!examples::is_staging_name("known-error"));
    }

    #[test]
    fn a_copy_past_the_bound_is_too_large() {
        let mut budget = 10;
        assert!(spend(&mut budget, 10).is_ok());
        assert_eq!(
            spend(&mut budget, 1),
            Err(VERIFY_INPUT_TOO_LARGE.to_owned())
        );
    }
}
