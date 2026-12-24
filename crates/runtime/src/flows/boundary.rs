//! The gates of a flow's own run (`spec/policy/flows.md`, at the flow's boundary): they read the
//! flow's current source and the current source of every child it pins, check each pin, and
//! prepare the flow's invocation, which runs no process and names its pins. The same evaluation
//! decides the flow's request and its dispatch transaction, from the facts each read.
//!
//! A step run's gates are the gates of a run of its child, with what [`gates::StepFacts`] adds,
//! and `gates::evaluate` applies them.
//!
//! **A sub-flow's run** is a step run of its parent and a flow's run of its own, and passes both
//! readings ([`SubFlowStep`]): its parent's capture, pin and grant, with the flow-run caller in
//! place of a principal, and its own boundary's capture of its children
//! (`spec/policy/flows.md`, at the flow's boundary).

use serde_json::{Value, json};

use overcoil_catalogue::{Catalogue, Composition, Entry};
use overcoil_engine::bind::BoundVersion2;
use overcoil_engine::environment::LoginUser;
use overcoil_format::v2::{self, Kind};
use overcoil_format::{Document, RunSetting, Severity, parse_document};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::FullDiskAccess;
use overcoil_store::chain::{ChainRecord, Integrity};
use overcoil_store::flows::StoppedBy;
use overcoil_store::invocation::{
    Basis, Eligibility, EligibilityBasis, INVOCATION_CANONICALIZATION_VERSION, InvocationRunner,
    PreparedCommand, PreparedInvocation, Responsibility, Scope,
};
use overcoil_store::policy::{ChildPin, Policy, Target};
use overcoil_store::profiles::ProfileRow;

use super::inputs;
use super::plan::{Plan, plan};
use crate::chain::ChainView;
use crate::error;
use crate::gates::{self, Definition};
use crate::spans;

/// What a flow's boundary reads.
pub(crate) struct FlowFacts<'a> {
    /// The flow file's catalogue entry.
    pub entry: &'a Entry,
    pub catalogue: &'a Catalogue,
    pub composition: &'a Composition,
    pub records: &'a [ChainRecord],
    pub integrity: Integrity,
    pub profiles: &'a [ProfileRow],
    /// The principal that requested the flow, or for a sub-flow the flow at the top of its chain,
    /// whose stricter settings reach every step; empty for a schedule's.
    pub principal_id: &'a str,
    pub schedule_id: Option<&'a str>,
    /// The flow's own inputs, as its request bound them.
    pub inputs: &'a BoundVersion2,
    pub commitment_key: &'a [u8],
    pub user: &'a LoginUser,
    pub full_disk_access: FullDiskAccess,
    /// The executable digest the request captured, which the boundary compares the flow's
    /// current source with.
    pub captured_digest: Option<&'a str>,
    /// What a sub-flow's run adds as a step run of its parent; none for a flow a principal or a
    /// schedule requested.
    pub step: Option<SubFlowStep<'a>>,
    /// Whether the run is an unattended flow run (`spec/policy/flows.md`, terms), which the
    /// admission gate holds to the engine's verdict computed now.
    pub unattended: bool,
    /// What a flow's run waiting for its boundary was requested on, which its dispatch never
    /// switches, or what the parent's boundary decided a sub-flow runs on; none where the
    /// evaluation decides it.
    pub basis: Option<EligibilityBasis>,
    /// What a run without approval reads, where this evaluation may admit one
    /// (`spec/policy/flows.md`, a flow without approval). None admits none.
    pub unapproved: Option<crate::unapproved::Unapproved<'a>>,
}

/// What a sub-flow's boundary reads as a step run of its parent (`spec/policy/flows.md`, at each
/// step's boundary): the source its parent's boundary captured, which it runs instead of its
/// file, the generation its parent pinned, the step's grant, and what stopped the parent.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SubFlowStep<'a> {
    pub source: &'a [u8],
    /// What the parent's approval holds for the step; none for a sub-flow of a flow that runs
    /// without approval, which is decided on its own: without approval when it qualifies, and
    /// under its own approval otherwise; and none for a changed sub-flow the parent's boundary
    /// found to need no approval, which runs without one or not at all ([`FlowFacts::basis`]).
    pub pin: Option<gates::StepPin<'a>>,
    /// What stopped the parent, as the flow-run caller gate reads it for the step.
    pub stopped: Option<StoppedBy>,
}

impl FlowPrepared {
    /// The run setting the flow's run proceeds under (`gates::run_setting`).
    pub fn run_setting(&self) -> RunSetting {
        gates::run_setting(self.policy, self.scope.as_ref(), self.covered)
    }
}

/// One pinned child as the flow's boundary read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CapturedChild {
    pub command_id: String,
    pub full_file_revision: String,
    pub bytes: Vec<u8>,
}

/// Everything a flow's dispatch decision relies on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FlowPrepared {
    pub invocation: PreparedInvocation,
    pub fingerprint: String,
    pub policy: Policy,
    /// The scope in force with `policy`; none for a policy with no scope, and under a step
    /// grant, whose mixed scope isn't carried.
    pub scope: Option<Scope>,
    pub target: Option<Target>,
    /// Whether the flow's own scope covers its inputs.
    pub covered: bool,
    pub plan: Plan,
    /// The flow's source as the boundary read it, and its revision.
    pub bytes: Vec<u8>,
    pub full_file_revision: String,
    pub children: Vec<CapturedChild>,
    pub timeout_seconds: u32,
    /// A run without approval, which rests on no admission and pins nothing
    /// (`spec/policy/flows.md`, a flow without approval).
    pub without_approval: bool,
}

/// The flow's file read and parsed: a valid version 2 flow that still holds the flow, with its
/// digests.
struct FlowDefinition {
    flow: v2::Command,
    bytes: Vec<u8>,
    full_file_revision: String,
    executable_digest: String,
    schema_digest: String,
    plan: Plan,
}

/// A flow's file as its admission is judged: the flow and its two digests.
#[derive(Clone, Copy)]
struct Digested<'a> {
    flow: &'a v2::Command,
    executable_digest: &'a str,
    schema_digest: &'a str,
}

impl FlowDefinition {
    fn digested(&self) -> Digested<'_> {
        Digested {
            flow: &self.flow,
            executable_digest: &self.executable_digest,
            schema_digest: &self.schema_digest,
        }
    }
}

/// A pinned child's entry and its definition, read now.
struct ChildDefinition {
    entry: Entry,
    command_id: String,
    kind: ChildKind,
    bytes: Vec<u8>,
}

/// What a pinned child is: a command a step runs, or a sub-flow.
enum ChildKind {
    Command(Box<Definition>),
    Flow(Box<FlowDefinition>),
}

impl ChildDefinition {
    fn executable_digest(&self) -> &str {
        match &self.kind {
            ChildKind::Command(definition) => &definition.executable_digest,
            ChildKind::Flow(definition) => &definition.executable_digest,
        }
    }

    fn full_file_revision(&self) -> &str {
        match &self.kind {
            ChildKind::Command(definition) => &definition.full_file_revision,
            ChildKind::Flow(definition) => &definition.full_file_revision,
        }
    }
}

pub(super) fn unsupported(member: &str) -> Box<ProtocolError> {
    error::error(
        "unsupported_format_version",
        format!("This runtime doesn\u{2019}t run a flow that uses {member}."),
        None,
        json!({"version": v2::FORMAT_VERSION}),
    )
}

fn holds_another() -> Box<ProtocolError> {
    error::error(
        "command_unavailable",
        "The file at this path now holds another command.",
        None,
        json!({"reason": "missing"}),
    )
}

/// The valid-definition gate for the flow's own source: it parses as a version 2 flow that
/// still holds the flow, exactly one file claims it, it has no composition error, and every
/// member it uses is one this runtime runs. A sub-flow's source is the one its parent's boundary
/// captured, which no edit or claim of its identity since reaches.
fn flow_definition(
    facts: &FlowFacts<'_>,
    flow_id: &str,
) -> Result<FlowDefinition, Box<ProtocolError>> {
    let entry = facts.entry;
    let bytes = match &facts.step {
        Some(step) => step.source.to_vec(),
        None => gates::read_source(entry, facts.full_disk_access, facts.user)?,
    };
    let flow = parse_flow(entry, flow_id, &bytes)?;
    if facts.step.is_none() {
        claimed_once(facts.composition, flow_id)?;
    }
    let definition = composed_flow(facts.composition, entry, flow, bytes)?;
    if facts
        .captured_digest
        .is_some_and(|captured| captured != definition.executable_digest)
    {
        return Err(error::error(
            "not_approved",
            "The flow\u{2019}s file changed after the run was requested.",
            None,
            json!({"reason": "changed_since_approval"}),
        ));
    }
    Ok(definition)
}

/// `identity_conflict` naming every file that claims `flow_id`, unless exactly one valid file
/// does.
fn claimed_once(composition: &Composition, flow_id: &str) -> Result<(), Box<ProtocolError>> {
    if composition.resolve(flow_id).is_some() {
        return Ok(());
    }
    let sources: Vec<Value> = composition
        .members()
        .iter()
        .filter(|member| member.id() == flow_id)
        .map(|member| json!({"root": member.root, "path": member.path}))
        .collect();
    Err(error::error(
        "identity_conflict",
        "More than one file claims this command\u{2019}s identity.",
        None,
        json!({"sources": sources}),
    ))
}

/// A flow's source parsed: a valid version 2 flow that holds `flow_id`.
fn parse_flow(
    entry: &Entry,
    flow_id: &str,
    bytes: &[u8],
) -> Result<v2::Command, Box<ProtocolError>> {
    let parsed = parse_document(bytes);
    let flow = match parsed.document {
        Some(Document::V2(command)) if command.kind == Kind::Flow => *command,
        Some(_) => return Err(holds_another()),
        None => {
            let mut refusal =
                error::simple("command_invalid", "The flow\u{2019}s file is invalid.");
            let source = entry.source_name();
            refusal.diagnostics = parsed
                .diagnostics
                .iter()
                .map(|d| spans::diagnostic(&source, bytes, d))
                .collect();
            return Err(refusal);
        }
    };
    if flow.frontmatter.id != flow_id {
        return Err(holds_another());
    }
    Ok(flow)
}

/// A parsed flow as the rest of the valid-definition gate reads it: no composition error, and
/// only members this runtime runs.
fn composed_flow(
    composition: &Composition,
    entry: &Entry,
    flow: v2::Command,
    bytes: Vec<u8>,
) -> Result<FlowDefinition, Box<ProtocolError>> {
    let composed = composition.check(&flow);
    if composed.iter().any(|d| d.severity == Severity::Error) {
        let mut refusal = error::simple(
            "command_invalid",
            "The flow doesn\u{2019}t fit the commands it names.",
        );
        let source = entry.source_name();
        refusal.diagnostics = composed
            .iter()
            .map(|d| spans::diagnostic(&source, &bytes, d))
            .collect();
        return Err(refusal);
    }
    let plan = plan(&flow).map_err(|unsupported_member| unsupported(unsupported_member.0))?;
    let document = Document::V2(Box::new(flow.clone()));
    Ok(FlowDefinition {
        full_file_revision: overcoil_format::full_file_revision(&bytes),
        schema_digest: document.schema_digest(),
        executable_digest: document.executable_digest(),
        flow,
        bytes,
        plan,
    })
}

/// The valid-definition gate for each child the flow names: a version 1 command, a version 2
/// work command, a service or a sub-flow exactly one present file claims, whose current source is
/// valid, a sub-flow's with no composition error and using only members this runtime runs. The
/// catalogue entry is the one the child's file is at.
fn child_definitions(
    facts: &FlowFacts<'_>,
    plan: &Plan,
) -> Result<Vec<ChildDefinition>, Box<ProtocolError>> {
    let mut children = Vec::new();
    for child in plan.children() {
        let resolved = facts
            .composition
            .resolve(&child)
            .map(|member| &member.document);
        let is_flow = matches!(resolved, Some(Document::V2(command)) if command.kind == Kind::Flow);
        // When no file or several claim the ID, its catalogue entries say which.
        let entry = present_entry(facts.catalogue, &child)?.clone();
        let bytes = gates::read_source(&entry, facts.full_disk_access, facts.user)?;
        let kind = if is_flow {
            let flow = parse_flow(&entry, &child, &bytes)?;
            ChildKind::Flow(Box::new(composed_flow(
                facts.composition,
                &entry,
                flow,
                bytes.clone(),
            )?))
        } else {
            ChildKind::Command(Box::new(gates::definition_of(
                &entry, &child, &bytes, None,
            )?))
        };
        children.push(ChildDefinition {
            entry,
            command_id: child,
            kind,
            bytes,
        });
    }
    Ok(children)
}

fn child_missing() -> Box<ProtocolError> {
    error::error(
        "command_unavailable",
        "A command the flow runs is no longer there.",
        None,
        json!({"reason": "missing"}),
    )
}

/// The one present catalogue entry of a child.
fn present_entry<'a>(
    catalogue: &'a Catalogue,
    child: &str,
) -> Result<&'a Entry, Box<ProtocolError>> {
    let entries: Vec<&Entry> = catalogue
        .by_id(child)
        .into_iter()
        .filter(|entry| entry.is_present())
        .collect();
    match entries.as_slice() {
        [entry] => Ok(*entry),
        [] => Err(child_missing()),
        several => {
            let sources: Vec<Value> = several
                .iter()
                .map(|e| json!({"root": e.root.name, "path": e.path}))
                .collect();
            Err(error::error(
                "identity_conflict",
                "More than one file claims the identity of a command the flow runs.",
                None,
                json!({"sources": sources}),
            ))
        }
    }
}

/// The flow's own admission gate (`spec/policy/admission.md`, as for any command): its root is
/// registered, its current generation is unrevoked and names this executable digest, schema
/// digest and root, was recorded after the root registration in force, carries no widening run
/// policy, and approves a flow. Answers the admission and the registration's sequence number.
fn flow_admission(
    chain: &ChainView<'_>,
    entry: &Entry,
    flow_id: &str,
    definition: Digested<'_>,
) -> Result<
    (
        crate::chain::Current<overcoil_store::policy::Admission>,
        u64,
    ),
    Box<ProtocolError>,
> {
    let name = &definition.flow.frontmatter.name;
    let root = chain.root(&entry.root.root_id).ok_or_else(|| {
        error::error(
            "not_approved",
            "The flow\u{2019}s root is no longer registered.",
            None,
            json!({"reason": "revoked"}),
        )
    })?;
    let admission = chain.admission(flow_id).ok_or_else(|| {
        error::error(
            "not_approved",
            format!("{name} has never been approved."),
            None,
            json!({"reason": "never_approved"}),
        )
    })?;
    if chain.admission_revoked(flow_id, admission.payload.generation) {
        return Err(error::error(
            "not_approved",
            format!("The approval of {name} was revoked."),
            None,
            json!({"reason": "revoked"}),
        ));
    }
    let admitted = &admission.payload;
    let unchanged = admitted.executable_digest == definition.executable_digest
        && admitted.schema_digest == definition.schema_digest
        && admitted.root == entry.root.root_id
        && root.seq <= admission.seq
        && admitted.flow.is_some()
        && !chain
            .run_policy(flow_id, admitted.generation)
            .is_some_and(|record| gates::widens(admitted, &record.payload));
    if !unchanged {
        return Err(error::error(
            "not_approved",
            format!("This version of {name} hasn\u{2019}t been approved."),
            None,
            json!({"reason": "changed_since_approval"}),
        ));
    }
    if !gates::records_buttons(chain, &admission, &definition.flow.frontmatter.buttons()) {
        return Err(gates::button_not_approved(name));
    }
    let root_seq = root.seq;
    Ok((admission, root_seq))
}

/// How a flow's pins hold: the ones that match their child, each with the sequence number of the
/// pinned admission, in the order of the pins; and the evidence of every other child, which runs
/// without approval, and of what is below it.
#[derive(Default)]
struct Held {
    pins: Vec<ChildPin>,
    seqs: Vec<u64>,
    without_approval: Vec<Eligibility>,
}

/// Whether every pin holds (`spec/policy/flows.md`, when a pin holds): the flow pins exactly the
/// children it names, and each pin matches its child ([`matching`]) or, for a `flow` that needs
/// approval itself, its child is enabled and runs without approval as it is now
/// ([`runs_without_approval`]), for a requester that may run commands so. A flow that needs none
/// leaves its approval behind instead. `depth` is how many flows below this one are read.
fn pins_hold(
    facts: &FlowFacts<'_>,
    chain: &ChainView<'_>,
    (entry, flow): (&Entry, Digested<'_>),
    pins: &[ChildPin],
    children: &[ChildDefinition],
    depth: usize,
) -> Result<Held, Box<ProtocolError>> {
    let pinned: Vec<&str> = pins.iter().map(|pin| pin.command_id.as_str()).collect();
    let named: Vec<&str> = children
        .iter()
        .map(|child| child.command_id.as_str())
        .collect();
    if pinned != named {
        return Err(gates::child_changed());
    }
    let takes_changed = needs_approval(facts, chain, entry, flow);
    let mut held = Held::default();
    for (pin, child) in pins.iter().zip(children) {
        let matched = matching(facts, chain, pin, child);
        // A sub-flow whose own pins no longer hold runs without approval when it can; otherwise
        // its own boundary refuses it.
        let stands = match (&matched, &child.kind) {
            (Some(admission), ChildKind::Flow(definition)) => {
                own_pins_hold(facts, chain, child, definition, &admission.payload, depth)?
            }
            (matched, _) => matched.is_some(),
        };
        if !stands
            && takes_changed
            && let Some(evidence) = runs_without_approval(facts, chain, child, depth)
        {
            if !crate::unapproved::requester_allowed(chain, facts.principal_id) {
                return Err(crate::unapproved::client_not_allowed(child.name()));
            }
            held.without_approval.extend(evidence);
            continue;
        }
        held.seqs
            .push(matched.ok_or_else(gates::child_changed)?.seq);
        held.pins.push(pin.clone());
    }
    Ok(held)
}

/// The pinned admission, when the pin matches its child: the child's current generation is the
/// pinned one, unrevoked, its current file has the pinned digest, and its admission still admits
/// that file with its profiles and root. A sub-flow's admits its file as the flow admission gate
/// does, its own pins aside.
fn matching(
    facts: &FlowFacts<'_>,
    chain: &ChainView<'_>,
    pin: &ChildPin,
    child: &ChildDefinition,
) -> Option<crate::chain::Current<overcoil_store::policy::Admission>> {
    let admits = match &child.kind {
        ChildKind::Command(definition) => {
            gates::admission(chain, &child.entry, definition, facts.profiles).is_ok()
        }
        ChildKind::Flow(definition) => flow_admission(
            chain,
            &child.entry,
            &child.command_id,
            definition.digested(),
        )
        .is_ok(),
    };
    chain.admission(&pin.command_id).filter(|current| {
        admits
            && current.payload.generation == pin.generation
            && !chain.admission_revoked(&pin.command_id, pin.generation)
            && child.executable_digest() == pin.executable_digest
    })
}

/// Whether the pins of a sub-flow's own `admission` hold, with a child that can't be read held by
/// none. A requester that may not run commands without approval is refused here, before anything
/// of the flow above starts.
fn own_pins_hold(
    facts: &FlowFacts<'_>,
    chain: &ChainView<'_>,
    child: &ChildDefinition,
    flow: &FlowDefinition,
    admission: &overcoil_store::policy::Admission,
    depth: usize,
) -> Result<bool, Box<ProtocolError>> {
    let (Some(depth), Ok(children)) = (depth.checked_sub(1), child_definitions(facts, &flow.plan))
    else {
        return Ok(false);
    };
    let pins = admission
        .flow
        .as_ref()
        .map(|flow| flow.children.as_slice())
        .unwrap_or_default();
    let named = (&child.entry, flow.digested());
    match pins_hold(facts, chain, named, pins, &children, depth) {
        Ok(_) => Ok(true),
        Err(refusal)
            if refusal.details.get("reason").and_then(Value::as_str)
                == Some("client_not_allowed") =>
        {
            Err(refusal)
        }
        Err(_) => Ok(false),
    }
}

/// Whether a flow needs approval as its file is, the buttons it is on included. True where nothing
/// that decides it was given, when no child runs without approval either.
fn needs_approval(
    facts: &FlowFacts<'_>,
    chain: &ChainView<'_>,
    entry: &Entry,
    flow: Digested<'_>,
) -> bool {
    facts.unapproved.is_none_or(|unapproved| {
        let needs =
            crate::unapproved::Needs::of_entry(chain, entry, Some(facts.principal_id), &unapproved);
        crate::unapproved::frontmatter_needs_approval(&flow.flow.frontmatter, &unapproved, &needs)
    })
}

/// The evidence of a child of an approved flow whose pin doesn't match it, and of what is below
/// it, when the child is enabled and runs without approval as it is now, decided as a flow
/// without approval decides one ([`Deciding::child`]); none for a child that needs approval,
/// whatever approval it has of its own, and none where nothing that decides it was given.
fn runs_without_approval(
    facts: &FlowFacts<'_>,
    chain: &ChainView<'_>,
    child: &ChildDefinition,
    depth: usize,
) -> Option<Vec<Eligibility>> {
    let unapproved = facts.unapproved?;
    match &child.kind {
        ChildKind::Command(definition) => gates::enabled(chain, &child.entry, definition),
        ChildKind::Flow(definition) => {
            flow_enabled(chain, &child.command_id, &definition.flow, &[])
        }
    }
    .ok()?;
    // The child's file is read here, not run, so a signing that failed is tried again.
    unapproved.starter.retry_signing();
    let mut evidence = Vec::new();
    Deciding::new(facts, chain, unapproved)
        .child(child, depth, &mut evidence)
        .ok()?;
    evidence
        .iter()
        .any(|found| {
            found.command_id == child.command_id && found.basis == EligibilityBasis::Ordinary
        })
        .then_some(evidence)
}

/// Whether the flow can run unattended now (`spec/policy/flows.md`, effective risk and unattended
/// runs): the engine's verdict computed again from the step grants and pins in force, never the
/// one its admission recorded.
fn runs_unattended(facts: &FlowFacts<'_>, flow: &v2::Command) -> bool {
    let protection = crate::access::protection(facts.records, facts.integrity, &facts.user.home);
    let world = crate::composite::facts::World {
        catalogue: facts.catalogue,
        composition: facts.composition,
        records: facts.records,
        profiles: facts.profiles,
        key: facts.commitment_key,
        without_approval: facts
            .unapproved
            .map(|unapproved| crate::unapproved::WithoutApproval {
                unapproved,
                protection: &protection,
            }),
    };
    crate::unattended::judged(&world, flow).verdict.eligible
}

/// The enabled gate for the flow and every child it pins: no current disable record, and no
/// `enabled: false` in a file.
fn flow_enabled(
    chain: &ChainView<'_>,
    flow_id: &str,
    flow: &v2::Command,
    children: &[ChildDefinition],
) -> Result<(), Box<ProtocolError>> {
    let name = &flow.frontmatter.name;
    if chain.disabled(flow_id) {
        return Err(error::error(
            "command_disabled",
            format!("{name} is disabled."),
            None,
            json!({"by": "person"}),
        ));
    }
    if flow.frontmatter.enabled == Some(false) {
        return Err(error::error(
            "command_disabled",
            format!("{name} sets enabled: false."),
            None,
            json!({"by": "file"}),
        ));
    }
    for child in children {
        match &child.kind {
            ChildKind::Command(definition) => gates::enabled(chain, &child.entry, definition)?,
            ChildKind::Flow(definition) => {
                flow_enabled(chain, &child.command_id, &definition.flow, &[])?;
            }
        }
    }
    Ok(())
}

/// Evaluates the gates of a flow's run in the registry's order up to the invocation gate and
/// prepares its invocation, reporting whether the flow's own scope covers its inputs. The
/// caller finishes the invocation gate, a covering scope or a confirmation, and the boundary
/// checks, as for any run.
pub(crate) fn evaluate(facts: &FlowFacts<'_>) -> Result<FlowPrepared, Box<ProtocolError>> {
    let chain = ChainView::new(facts.records);
    let entry = facts.entry;
    // A sub-flow is the child its parent's step names, whatever file claims its ID now.
    let flow_id = match &facts.step {
        Some(_) => entry.id.clone().ok_or_else(holds_another)?,
        None => facts
            .composition
            .members()
            .iter()
            .find(|member| member.root == entry.root.name && member.path == entry.path)
            .map(|member| member.id().to_owned())
            .ok_or_else(holds_another)?,
    };

    let definition = flow_definition(facts, &flow_id)?;
    let children = child_definitions(facts, &definition.plan)?;
    gates::integrity(facts.integrity)?;
    let pin = facts.step.as_ref().and_then(|step| step.pin);
    if let Some(pin) = &pin {
        gates::pinned_with(&chain, &flow_id, pin.generation, pin.grant.is_some())?;
    }
    // Any flow but one below a flow without approval runs under its approval when that admits it
    // and its pins hold, and without approval only when that refuses and every condition holds.
    // A sub-flow of a flow without approval is decided the other way round, as its parent's
    // every step is: without approval when it qualifies, and otherwise under its own approval.
    let approval = approval_of(facts, &chain, &flow_id, &definition, &children);
    let (approved, evidence) = if facts.step.is_some() && pin.is_none() {
        let refusal = match &approval {
            Ok(_) => gates::step_needs_approval(&definition.flow.frontmatter.name),
            Err(refusal) => refusal.clone(),
        };
        match (
            unapproved_flow(facts, &chain, &flow_id, &definition, &children, refusal),
            approval,
        ) {
            (Ok(evidence), _) => (None, evidence),
            // A changed sub-flow its approved parent found to need no approval never runs under
            // its own instead.
            (Err(refusal), _) if facts.basis == Some(EligibilityBasis::Ordinary) => {
                return Err(refusal);
            }
            (Err(_), Ok(approved)) => (Some(approved), Vec::new()),
            (Err(refusal), Err(_)) => return Err(refusal),
        }
    } else {
        match (facts.basis, approval) {
            (None | Some(EligibilityBasis::Admitted), Ok(approved)) => (Some(approved), Vec::new()),
            (Some(EligibilityBasis::Admitted), Err(refusal)) => return Err(refusal),
            (Some(EligibilityBasis::Ordinary), Ok(_)) => (
                None,
                unapproved_flow(
                    facts,
                    &chain,
                    &flow_id,
                    &definition,
                    &children,
                    gates::request_again(&definition.flow.frontmatter.name),
                )?,
            ),
            (_, Err(refusal)) => (
                None,
                unapproved_flow(facts, &chain, &flow_id, &definition, &children, refusal)?,
            ),
        }
    };
    let evidence = match &approved {
        // Every child whose pin matches was read against its own approval, and every other one
        // runs without approval.
        Some(approved) => ordered(
            children
                .iter()
                .filter(|child| {
                    approved
                        .pins
                        .iter()
                        .any(|pin| pin.command_id == child.command_id)
                })
                .map(|child| child.evidence(EligibilityBasis::Admitted, Responsibility::Overcoil))
                .chain(approved.without_approval.iter().cloned())
                .chain([own_evidence(
                    &flow_id,
                    &definition,
                    EligibilityBasis::Admitted,
                )])
                .collect(),
        ),
        None => ordered(evidence),
    };
    if facts.unattended && !runs_unattended(facts, &definition.flow) {
        return Err(error::error(
            "not_approved",
            "The flow can\u{2019}t run unattended with the grants and approvals in force now.",
            None,
            json!({"reason": "not_unattended"}),
        ));
    }
    flow_enabled(&chain, &flow_id, &definition.flow, &children)?;
    match (&facts.step, facts.schedule_id) {
        (Some(step), _) => gates::flow_run_caller(step.stopped)?,
        (None, Some(schedule_id)) => gates::schedule_caller(&chain, schedule_id, &flow_id)?,
        (None, None) => gates::caller(
            &chain,
            facts.principal_id,
            &flow_id,
            &definition.flow.frontmatter.buttons(),
        )?,
    }

    let bound = inputs::as_bound(facts.inputs);
    let (policy, scope, target, policy_seq, covered) = match &approved {
        Some(approved) => {
            let in_force = gates::invocation(
                &chain,
                &flow_id,
                &approved.admission.payload,
                &bound,
                facts.commitment_key,
            );
            // A sub-flow runs under its step grant while the grant lies within its own policy in
            // force.
            match &pin {
                Some(pin) => {
                    gates::under_grant(pin.grant, in_force, &bound, &flow_id, facts.commitment_key)
                }
                None => in_force,
            }
        }
        // A flow without approval proceeds under its file's run setting, as an approval would
        // record it (`spec/policy/policies.json`, `run_settings`).
        None => {
            match crate::decisions::recorded_policy(definition.flow.frontmatter.run_setting()) {
                Some((policy, scope)) => {
                    let covered = scope.is_some();
                    (policy, scope, None, None, covered)
                }
                None => (Policy::Confirm, None, None, None, false),
            }
        }
    };
    let root_seq = match &approved {
        Some(approved) => approved.root_seq,
        None => chain
            .root(&entry.root.root_id)
            .map(|root| root.seq)
            .ok_or_else(|| gates::step_needs_approval(&definition.flow.frontmatter.name))?,
    };
    let timeout_seconds = definition
        .flow
        .frontmatter
        .timeout_seconds
        // A flow that parses declares its timeout (`spec/format/flows.md`).
        .ok_or_else(|| error::simple("command_invalid", "The flow declares no timeout."))?;
    let invocation = PreparedInvocation {
        basis: Basis {
            admission: approved.as_ref().map(|approved| approved.admission.seq),
            children: Some(
                approved
                    .as_ref()
                    .map(|approved| approved.child_seqs.clone())
                    .unwrap_or_default(),
            ),
            eligibility: Some(evidence),
            flow: pin.map(|pin| pin.flow_admission),
            policy: policy_seq,
            profiles: Vec::new(),
            root: root_seq,
        },
        canonicalization: INVOCATION_CANONICALIZATION_VERSION,
        children: Some(
            approved
                .as_ref()
                .map(|approved| approved.pins.clone())
                .unwrap_or_default(),
        ),
        command: PreparedCommand {
            executable_digest: definition.executable_digest.clone(),
            full_file_revision: definition.full_file_revision.clone(),
            id: flow_id.clone(),
            path: entry.path.clone(),
            root: entry.root.name.clone(),
            schema_digest: definition.schema_digest.clone(),
        },
        cwd: None,
        env: None,
        executable: None,
        generation: approved
            .as_ref()
            .map(|approved| approved.admission.payload.generation),
        inputs: gates::committed_inputs(&bound, &flow_id, facts.commitment_key),
        policy,
        profiles: None,
        runner: InvocationRunner::Flow,
        timeout_seconds,
    };
    let fingerprint = gates::fingerprint(&invocation);
    Ok(FlowPrepared {
        invocation,
        fingerprint,
        policy,
        scope,
        target,
        covered,
        plan: definition.plan,
        full_file_revision: definition.full_file_revision,
        bytes: definition.bytes,
        children: children
            .into_iter()
            .map(|child| CapturedChild {
                full_file_revision: child.full_file_revision().to_owned(),
                command_id: child.command_id,
                bytes: child.bytes,
            })
            .collect(),
        timeout_seconds,
        without_approval: approved.is_none(),
    })
}

/// What a flow's run under its approval rests on.
struct Approved {
    admission: crate::chain::Current<overcoil_store::policy::Admission>,
    root_seq: u64,
    /// The pins that match their child, and the sequence number of each pinned admission.
    pins: Vec<ChildPin>,
    child_seqs: Vec<u64>,
    /// The evidence of every other child, which runs without approval.
    without_approval: Vec<Eligibility>,
}

/// The flow's own approval, when it admits the flow's file and every pin holds.
fn approval_of(
    facts: &FlowFacts<'_>,
    chain: &ChainView<'_>,
    flow_id: &str,
    definition: &FlowDefinition,
    children: &[ChildDefinition],
) -> Result<Approved, Box<ProtocolError>> {
    let (admission, root_seq) = flow_admission(chain, facts.entry, flow_id, definition.digested())?;
    let pins = admission
        .payload
        .flow
        .as_ref()
        .map(|flow| flow.children.clone())
        .unwrap_or_default();
    let held = pins_hold(
        facts,
        chain,
        (facts.entry, definition.digested()),
        &pins,
        children,
        overcoil_catalogue::MAX_FLOW_DEPTH as usize,
    )?;
    Ok(Approved {
        admission,
        root_seq,
        pins: held.pins,
        child_seqs: held.seqs,
        without_approval: held.without_approval,
    })
}

/// The evidence of each evaluated command once, ordered by command ID
/// (`spec/policy/dispatch.md`, eligibility evidence).
fn ordered(mut evidence: Vec<Eligibility>) -> Vec<Eligibility> {
    evidence.sort_by(|a, b| a.command_id.cmp(&b.command_id));
    evidence.dedup_by(|a, b| a.command_id == b.command_id);
    evidence
}

/// A flow's own evidence: it has no process, so nothing says how one starts.
fn own_evidence(flow_id: &str, flow: &FlowDefinition, basis: EligibilityBasis) -> Eligibility {
    Eligibility {
        basis,
        command_id: flow_id.to_owned(),
        content_revision: overcoil_format::content_revision(&flow.bytes),
        dependency_revision: None,
        responsibility: None,
        review: None,
    }
}

impl ChildDefinition {
    fn name(&self) -> &str {
        match &self.kind {
            ChildKind::Command(definition) => &definition.command.frontmatter.name,
            ChildKind::Flow(definition) => &definition.flow.frontmatter.name,
        }
    }

    fn evidence(&self, basis: EligibilityBasis, responsibility: Responsibility) -> Eligibility {
        Eligibility {
            basis,
            command_id: self.command_id.clone(),
            content_revision: overcoil_format::content_revision(&self.bytes),
            dependency_revision: None,
            responsibility: match self.kind {
                ChildKind::Command(_) => Some(responsibility),
                ChildKind::Flow(_) => None,
            },
            review: None,
        }
    }
}

/// What the children that may run without approval are decided with.
struct Deciding<'a, 'b> {
    facts: &'a FlowFacts<'b>,
    chain: &'a ChainView<'a>,
    unapproved: crate::unapproved::Unapproved<'b>,
    protection: overcoil_engine::locations::Protection,
}

/// The admission gate's answer for a flow's run without approval, when its approval refused with
/// `not_approved` (`spec/policy/flows.md`, a flow without approval): the evaluation may admit
/// one, the flow's root is registered, the person withdrew no approval of this version, and the
/// flow's own file and requester meet the conditions, a sub-flow's requester left out, whose
/// parent's boundary read it. Then every step that runs without a person has a child that
/// qualifies or has an approval in force, at any depth, so a missing one is found before anything
/// runs; the refusal carries that child's reason and names it. A step behind a person is read
/// when it is reached. A version the person declined is refused with the reason `rejected`; every
/// other failure of the flow's own leaves `refusal` standing. Answers the evidence of every
/// command it evaluated.
fn unapproved_flow(
    facts: &FlowFacts<'_>,
    chain: &ChainView<'_>,
    flow_id: &str,
    definition: &FlowDefinition,
    children: &[ChildDefinition],
    refusal: Box<ProtocolError>,
) -> Result<Vec<Eligibility>, Box<ProtocolError>> {
    let Some(unapproved) = facts.unapproved else {
        return Err(refusal);
    };
    let sub_flow = facts.step.as_ref().is_some_and(|step| step.pin.is_none());
    if refusal.code != "not_approved" || (facts.step.is_some() && !sub_flow) {
        return Err(refusal);
    }
    let deciding = Deciding::new(facts, chain, unapproved);
    // The approval keys in force for the flow in its folder, for the run's requester.
    let needs = crate::unapproved::Needs::of_entry(
        chain,
        facts.entry,
        Some(facts.principal_id),
        &unapproved,
    );
    let by_button =
        !sub_flow && crate::unapproved::button_requester(chain, facts.principal_id, &needs);
    if by_button {
        return Err(refusal);
    }
    deciding.flow_qualifies(facts.entry, flow_id, definition, sub_flow, refusal)?;
    // The children's files are read below, not run, so a signing that failed is tried again here.
    unapproved.starter.retry_signing();
    let mut evidence = vec![own_evidence(
        flow_id,
        definition,
        EligibilityBasis::Ordinary,
    )];
    deciding.children(
        &definition.plan,
        children,
        overcoil_catalogue::MAX_FLOW_DEPTH as usize,
        &mut evidence,
    )?;
    if !sub_flow && !crate::unapproved::requester_allowed(chain, facts.principal_id) {
        return Err(crate::unapproved::client_not_allowed(
            &definition.flow.frontmatter.name,
        ));
    }
    Ok(evidence)
}

impl<'a, 'b> Deciding<'a, 'b> {
    fn new(
        facts: &'a FlowFacts<'b>,
        chain: &'a ChainView<'a>,
        unapproved: crate::unapproved::Unapproved<'b>,
    ) -> Self {
        Self {
            facts,
            chain,
            unapproved,
            protection: crate::access::protection(facts.records, facts.integrity, &facts.user.home),
        }
    }

    /// Whether a flow's own file lets it run without approval, or `refusal`. The buttons a
    /// `sub_flow` is on aren't read, since the button names the flow above it.
    fn flow_qualifies(
        &self,
        entry: &Entry,
        flow_id: &str,
        flow: &FlowDefinition,
        sub_flow: bool,
        refusal: Box<ProtocolError>,
    ) -> Result<(), Box<ProtocolError>> {
        let mut needs = crate::unapproved::Needs::of_entry(
            self.chain,
            entry,
            Some(self.facts.principal_id),
            &self.unapproved,
        );
        needs.button &= !sub_flow;
        if self.chain.root(&entry.root.root_id).is_none()
            || crate::unapproved::withdrawn(self.chain, flow_id, Some(&flow.executable_digest))
            || crate::unapproved::frontmatter_needs_approval(
                &flow.flow.frontmatter,
                &self.unapproved,
                &needs,
            )
        {
            return Err(refusal);
        }
        let content = overcoil_format::content_revision(&flow.bytes);
        if crate::unapproved::declined(
            &self.unapproved,
            flow_id,
            &[&flow.full_file_revision, &content],
            &needs,
        ) {
            return Err(crate::unapproved::rejected(&flow.flow.frontmatter.name));
        }
        Ok(())
    }

    /// Reads each child of a flow without approval, `depth` flows below it at most: the one a
    /// step runs without a person must run without approval or under its own approval, and any
    /// other gives its evidence when it would.
    fn children(
        &self,
        plan: &Plan,
        children: &[ChildDefinition],
        depth: usize,
        evidence: &mut Vec<Eligibility>,
    ) -> Result<(), Box<ProtocolError>> {
        for child in children {
            let alone = plan
                .steps
                .iter()
                .any(|step| step.child == child.command_id && step.person.is_none());
            let mut found = Vec::new();
            match self.child(child, depth, &mut found) {
                Ok(()) => evidence.append(&mut found),
                Err(refusal) if alone => return Err(names_child(refusal, child)),
                Err(_) => {}
            }
        }
        Ok(())
    }

    /// How a step's run of `child` would be admitted now, read from the source this boundary
    /// read: without approval when it qualifies, else under its own approval in force. The rest
    /// of condition 6 belongs to the step run's own prepared invocation.
    fn child(
        &self,
        child: &ChildDefinition,
        depth: usize,
        evidence: &mut Vec<Eligibility>,
    ) -> Result<(), Box<ProtocolError>> {
        match &child.kind {
            ChildKind::Command(definition) => {
                let approved =
                    gates::admission(self.chain, &child.entry, definition, self.facts.profiles);
                match self.command_qualifies(child, definition) {
                    Ok(responsibility) => {
                        evidence.push(child.evidence(EligibilityBasis::Ordinary, responsibility));
                        Ok(())
                    }
                    Err(rejected) => match approved {
                        Ok(_) => {
                            evidence.push(
                                child
                                    .evidence(EligibilityBasis::Admitted, Responsibility::Overcoil),
                            );
                            Ok(())
                        }
                        Err(refusal) => Err(rejected.unwrap_or(refusal)),
                    },
                }
            }
            ChildKind::Flow(definition) => {
                let depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| gates::step_needs_approval(&definition.flow.frontmatter.name))?;
                let children = child_definitions(self.facts, &definition.plan)?;
                let approval = flow_admission(
                    self.chain,
                    &child.entry,
                    &child.command_id,
                    definition.digested(),
                )
                .and_then(|(admission, _)| {
                    let pins = admission
                        .payload
                        .flow
                        .map(|flow| flow.children)
                        .unwrap_or_default();
                    let named = (&child.entry, definition.digested());
                    pins_hold(self.facts, self.chain, named, &pins, &children, depth).map(|_| ())
                });
                let refusal = match &approval {
                    Ok(()) => gates::step_needs_approval(&definition.flow.frontmatter.name),
                    Err(refusal) => refusal.clone(),
                };
                let mut below =
                    vec![child.evidence(EligibilityBasis::Ordinary, Responsibility::Overcoil)];
                let ordinary = self
                    .flow_qualifies(&child.entry, &child.command_id, definition, true, refusal)
                    .and_then(|()| self.children(&definition.plan, &children, depth, &mut below));
                match (ordinary, approval) {
                    (Ok(()), _) => evidence.append(&mut below),
                    (Err(_), Ok(())) => evidence
                        .push(child.evidence(EligibilityBasis::Admitted, Responsibility::Overcoil)),
                    (Err(refusal), Err(_)) => return Err(refusal),
                }
                Ok(())
            }
        }
    }

    /// Whether a command child qualifies to run without approval, and how it would start; or the
    /// refusal of a version the person declined, and none where the child's admission state says
    /// why.
    fn command_qualifies(
        &self,
        child: &ChildDefinition,
        definition: &Definition,
    ) -> Result<Responsibility, Option<Box<ProtocolError>>> {
        // The keys in force for the child in its own folder, for the flow's requester.
        let needs = crate::unapproved::Needs::of_entry(
            self.chain,
            &child.entry,
            Some(self.facts.principal_id),
            &self.unapproved,
        );
        let fixes = crate::unapproved::fixed_by_file(
            &definition.command,
            definition
                .version_2
                .as_ref()
                .map(|version_2| version_2.params.as_slice()),
            &self.protection,
            self.unapproved.starter,
        );
        let qualifies = self.chain.root(&child.entry.root.root_id).is_some()
            && !crate::unapproved::withdrawn(
                self.chain,
                &child.command_id,
                Some(&definition.executable_digest),
            )
            && !crate::unapproved::command_needs_approval(
                &definition.command,
                &self.unapproved,
                &needs,
            )
            && !fixes.need_approval(&needs, self.unapproved.starter);
        if !qualifies {
            return Err(None);
        }
        if crate::unapproved::declined(
            &self.unapproved,
            &child.command_id,
            &[&definition.full_file_revision, &definition.content_revision],
            &needs,
        ) {
            return Err(Some(crate::unapproved::rejected(
                &definition.command.frontmatter.name,
            )));
        }
        Ok(fixes.responsibility())
    }
}

/// A child's refusal as its flow's, saying which command waits for the person: the flow itself
/// never does.
fn names_child(mut refusal: Box<ProtocolError>, child: &ChildDefinition) -> Box<ProtocolError> {
    let name = child.name();
    if refusal.code == "not_approved" {
        refusal.message = format!(
            "The flow runs {name}, which can\u{2019}t run yet. {}",
            refusal.message
        );
    }
    refusal
}

/// A flow's gates as its preview forecasts them, with the file they were read from
/// (`spec/protocol/operations.md`, `run.preview`).
pub(crate) struct FlowForecast {
    /// The flow as its file holds it now.
    pub flow: v2::Command,
    pub full_file_revision: String,
    pub executable_digest: String,
    pub schema_digest: String,
    /// Each gate in the registry's order.
    pub gates: Vec<gates::GateForecast>,
    /// The fingerprint of the invocation a request of the flow would prepare now; none when its
    /// gates refuse it before the invocation gate.
    pub fingerprint: Option<String>,
}

/// Forecasts the gates of a flow's run at its boundary, as [`evaluate`] reads them, deciding
/// nothing: a principal's run requested by hand, its pins included. A flow whose own file can't
/// be read, is invalid, holds another command or is claimed by several files is refused as a
/// request is. A composition error, a member this runtime doesn't run, or a child the
/// valid-definition gate would refuse is that gate forecast to fail; the admission and enabled
/// gates then read the flow alone and are unknown when it passes, since no pin can be judged
/// against a child that isn't read. The integrity gate is unknown while the chain verifies, as
/// a command's preview reports it, and the invocation gate passes only when the flow's own
/// scope covers its inputs.
pub(crate) fn forecast(facts: &FlowFacts<'_>) -> Result<FlowForecast, Box<ProtocolError>> {
    use gates::ForecastStatus;

    let chain = ChainView::new(facts.records);
    let entry = facts.entry;
    let flow_id = entry.id.clone().ok_or_else(holds_another)?;
    let bytes = gates::read_source(entry, facts.full_disk_access, facts.user)?;
    let flow = parse_flow(entry, &flow_id, &bytes)?;
    claimed_once(facts.composition, &flow_id)?;
    let document = Document::V2(Box::new(flow.clone()));
    let executable_digest = document.executable_digest();
    let schema_digest = document.schema_digest();
    let full_file_revision = overcoil_format::full_file_revision(&bytes);

    let children = composed_flow(facts.composition, entry, flow.clone(), bytes)
        .and_then(|definition| child_definitions(facts, &definition.plan));
    let (valid, children) = match children {
        Ok(children) => (Ok(()), Some(children)),
        Err(error) => (Err(error), None),
    };
    let digested = Digested {
        flow: &flow,
        executable_digest: &executable_digest,
        schema_digest: &schema_digest,
    };
    let admitted = flow_admission(&chain, entry, &flow_id, digested);
    let pins = admitted.as_ref().ok().map(|(admission, _)| {
        admission
            .payload
            .flow
            .as_ref()
            .map(|flow| flow.children.clone())
            .unwrap_or_default()
    });
    // The pins hold, or no child was read to judge them by.
    let pinned = match (&pins, &children) {
        (Some(pins), Some(children)) => Some(pins_hold(
            facts,
            &chain,
            (entry, digested),
            pins,
            children,
            overcoil_catalogue::MAX_FLOW_DEPTH as usize,
        )),
        _ => None,
    };
    let enabled = flow_enabled(
        &chain,
        &flow_id,
        &flow,
        children.as_deref().unwrap_or_default(),
    );
    // A flow no approval admits passes the admission gate when it runs without approval, and its
    // file's run setting decides the invocation gate.
    let evaluated = evaluate(facts);
    // The run's own refusal says which condition or which child stops it.
    let not_allowed = evaluated
        .as_ref()
        .err()
        .filter(|error| error.code == "not_approved");
    let evaluated = evaluated.as_ref().ok();
    let without_approval = evaluated.filter(|prepared| prepared.without_approval);
    let covered = match (&admitted, &pinned) {
        _ if without_approval.is_some() => {
            without_approval.is_some_and(|prepared| prepared.covered)
        }
        (Ok((admission, _)), Some(Ok(_))) => {
            gates::invocation(
                &chain,
                &flow_id,
                &admission.payload,
                &inputs::as_bound(facts.inputs),
                facts.commitment_key,
            )
            .4
        }
        _ => false,
    };
    let fail = |error: &ProtocolError| {
        (
            ForecastStatus::Fail,
            Some(error.code.clone()),
            Some(error.details.clone()),
        )
    };
    let pass = (ForecastStatus::Pass, None, None);
    let unknown = (ForecastStatus::Unknown, None, None);
    let gates = gates::gate_names()
        .into_iter()
        .map(|gate| {
            let (status, code, details) = match gate.as_str() {
                "valid_definition" => valid.as_ref().err().map_or(pass.clone(), |e| fail(e)),
                "integrity" => match gates::integrity(facts.integrity) {
                    Ok(()) => unknown.clone(),
                    Err(error) => fail(&error),
                },
                "admission" => match (&admitted, &pinned) {
                    _ if without_approval.is_some() => pass.clone(),
                    _ if let Some(error) = not_allowed => fail(error),
                    (Err(error), _) | (Ok(_), Some(Err(error))) => fail(error),
                    (Ok(_), Some(Ok(_))) => pass.clone(),
                    (Ok(_), None) => unknown.clone(),
                },
                "enabled" => match (&enabled, &children) {
                    (Err(error), _) => fail(error),
                    (Ok(()), Some(_)) => pass.clone(),
                    (Ok(()), None) => unknown.clone(),
                },
                "caller" => gates::caller(
                    &chain,
                    facts.principal_id,
                    &flow_id,
                    &flow.frontmatter.buttons(),
                )
                .err()
                .map_or(pass.clone(), |e| fail(&e)),
                "invocation" if covered => pass.clone(),
                _ => unknown.clone(),
            };
            gates::GateForecast {
                gate,
                status,
                code,
                details,
            }
        })
        .collect();
    let fingerprint = evaluated.map(|prepared| prepared.fingerprint.clone());
    Ok(FlowForecast {
        flow,
        full_file_revision,
        executable_digest,
        schema_digest,
        gates,
        fingerprint,
    })
}
