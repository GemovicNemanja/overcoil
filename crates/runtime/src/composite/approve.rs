//! The rules a flow's approval adds to `decision.admit`'s, as a function of values
//! (`spec/policy/decisions.md`, approving a flow): no composition error, the children approved
//! with it and the pins the person reviewed, the grants' form, and each grant the one the runtime
//! derives from its child, within the child's policy, in that order, the first failing one
//! deciding the answer. The caller supplies what the flow and its children are now and checks
//! everything else `decision.admit` checks, presence included, and the flow's own policy, which
//! records its run setting whatever its effective risk.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use overcoil_format::Risk;
use overcoil_format::v2;
use overcoil_protocol::decisions::ChildApproval;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::RunPolicy;
use overcoil_store::policy::{Admission, ChildPin, Policy, StepGrant, UnattendedVerdict};

use super::rules::{self, ChildPolicy, GrantStep, VerdictStep};
use crate::error;

/// What a flow's file holds that its approval reads.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowFacts {
    pub command_id: String,
    pub risk: Risk,
    /// Whether composition reports an error for the flow (`spec/format/composition.md`).
    pub composition_error: bool,
    /// Every call step and service, in written order.
    pub steps: Vec<GrantStep>,
}

/// A child's approval in force that admits its current file: the admission, and its policy in
/// force.
#[derive(Debug, Clone, PartialEq)]
pub struct Approved {
    pub admission: Admission,
    pub policy: ChildPolicy,
}

/// What a child is now, as a flow's approval reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct ChildFacts {
    pub command_id: String,
    pub is_flow: bool,
    pub risk: Risk,
    /// A command's `risk`, a sub-flow's own effective risk.
    pub effective_risk: Risk,
    pub params: Vec<v2::Parameter>,
    pub executable_digest: String,
    pub schema_digest: String,
    pub full_file_revision: String,
    /// The current admission generation, revoked or not; none when never approved.
    pub generation: Option<u64>,
    /// The approval in force when it admits the child's current file, or the refusal the
    /// admission gate gives a run of it now.
    pub approval: Result<Approved, Box<ProtocolError>>,
    /// The child's run setting when it runs without approval, which decides its step in a flow
    /// without approval; none when it needs approval, or where nothing asked.
    pub without_approval: Option<overcoil_format::RunSetting>,
    /// For a sub-flow, whether it can run unattended now.
    pub runs_unattended: bool,
    /// The approval a flow's tap would give the child with the flow, with the admission it would
    /// append: some only for a child with no approval in force that admits its file and that
    /// needs no approval (`spec/policy/flows.md`, children approved with the flow).
    pub with_flow: Option<WithFlow>,
}

/// The approval a flow's tap gives a child with the flow.
#[derive(Debug, Clone, PartialEq)]
pub struct WithFlow {
    pub approved: Approved,
    /// For a sub-flow, the admissions its own needs beside it, ordered by command ID: each
    /// command and flow below it with no approval in force that needs none.
    pub below: Vec<Admission>,
    /// For a sub-flow, whether it can run unattended once they are appended.
    pub runs_unattended: bool,
}

impl ChildFacts {
    /// The approval in force, when it admits the file.
    pub fn approved(&self) -> Option<&Approved> {
        self.approval.as_ref().ok()
    }
}

/// The members of `decision.admit` a flow's approval adds, and the flow's own policy.
#[derive(Debug, Clone, Copy)]
pub struct FlowDecision<'a> {
    /// The decision's pointer, which a refusal's field starts with: `/params/decision`, or a
    /// `readmit` entry's.
    pub at: &'a str,
    pub policy: Policy,
    pub children: Option<&'a [Map<String, Value>]>,
    pub step_grants: Option<&'a [Map<String, Value>]>,
    /// The children the decision approves with the flow.
    pub approve_children: &'a [ChildApproval],
}

/// What the rules established: the pins as the person reviewed them, the grants, and the
/// engine's verdict with those.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    /// The admission of each child approved with the flow, in the decision's order, each
    /// appended before the flow's; `examples` is the caller's to record.
    pub approved_with: Vec<Admission>,
    pub pins: Vec<ChildPin>,
    pub grants: Vec<StepGrant>,
    pub effective_risk: Risk,
    pub unattended: UnattendedVerdict,
}

fn invalid(field: &str, message: &str) -> Box<ProtocolError> {
    error::error("invalid_params", message, Some(field), json!({}))
}

/// The record schema's policy for the protocol's.
pub fn policy_of(policy: RunPolicy) -> Policy {
    match policy {
        RunPolicy::Confirm => Policy::Confirm,
        RunPolicy::AllowScoped => Policy::AllowScoped,
        RunPolicy::ConfirmTarget => Policy::ConfirmTarget,
    }
}

/// The verdict of a flow whose steps run under `grants`, judged against each child's policy in
/// force, with every pin holding. A step with no grant, or whose child has no approval in force
/// that admits its file, counts as one whose grant isn't `allow_scoped` or doesn't lie within its
/// child.
pub fn verdict_with(
    flow: &FlowFacts,
    children: &BTreeMap<String, ChildFacts>,
    grants: &[StepGrant],
) -> (Risk, UnattendedVerdict) {
    let steps: Vec<VerdictStep> = flow
        .steps
        .iter()
        .map(|step| {
            let child = children.get(&step.child);
            let grant = grants.iter().find(|grant| grant.step == step.id);
            VerdictStep {
                id: step.id.clone(),
                person: step.person,
                grant: grant.map(|grant| {
                    let within = child
                        .and_then(ChildFacts::approved)
                        .is_some_and(|approved| approved.policy.exceeded_by(grant).is_none());
                    (grant.policy, within)
                }),
                child_risk: child.map_or(Risk::Destructive, |child| child.effective_risk),
                child_declares_sensitive: child
                    .is_none_or(|child| rules::declares_sensitive(&child.params)),
                child_is_flow: child.is_some_and(|child| child.is_flow),
                child_runs_unattended: child.is_some_and(|child| child.runs_unattended),
                pin_holds: true,
            }
        })
        .collect();
    rules::verdict(flow.risk, &steps)
}

/// The grant the runtime derives for a step from its child (`spec/policy/flows.md`, step grants)
/// and the first rule of a grant never exceeding its child that it fails, none when it lies
/// within the child's policy in force; none at all for a child with no approval in force that
/// admits its file, which has no policy to derive from. A literal the child's declaration
/// refuses is a composition error of the flow.
pub fn derived(
    step: &GrantStep,
    child: &ChildFacts,
    key: &[u8],
) -> Result<Option<(StepGrant, Option<crate::gates::Exceeds>)>, Box<ProtocolError>> {
    let Some(approved) = child.approved() else {
        return Ok(None);
    };
    let scope = rules::derive_scope(&step.child, &child.params, &step.bindings, key)
        .map_err(|_| underivable())?;
    let grant = rules::derive_grant(step, &approved.policy, scope);
    let exceeds = approved.policy.exceeded_by(&grant);
    Ok(Some((grant, exceeds)))
}

fn underivable() -> Box<ProtocolError> {
    error::simple(
        "command_invalid",
        "The flow binds a value its child\u{2019}s declaration refuses.",
    )
}

fn exceeds_child(grant: &StepGrant, rule: crate::gates::Exceeds) -> Box<ProtocolError> {
    error::error(
        "step_grant_exceeds_child",
        "A step grant isn\u{2019}t the one the runtime derives from its child, or would let the child run more freely than its own approval.",
        None,
        json!({"step": grant.step, "command_id": grant.command_id, "reason": rule.reason()}),
    )
}

/// The flow's effective risk: its own `risk` and the effective risk of the child of every step
/// that runs without a person.
pub fn effective_risk(flow: &FlowFacts, children: &BTreeMap<String, ChildFacts>) -> Risk {
    flow.steps
        .iter()
        .filter(|step| step.runs_without_a_person())
        .fold(flow.risk, |risk, step| {
            rules::higher(
                risk,
                children
                    .get(&step.child)
                    .map_or(Risk::Destructive, |child| child.effective_risk),
            )
        })
}

/// The children as a flow's approval reads them once those its tap approves with it are read as
/// approved, and those children's admissions, in command ID order.
pub type ReadWithFlow = (BTreeMap<String, ChildFacts>, Vec<Admission>);

/// Whether a flow's tap approves a child with it: a command or a sub-flow with no approval in
/// force that admits its file, that needs no approval.
fn approvable_with_flow(child: &ChildFacts) -> Option<&WithFlow> {
    child.with_flow.as_ref().filter(|_| child.approval.is_err())
}

/// `child` read as approved with the flow: its approval and generation are the ones its
/// admission would record.
fn approved_with_flow(child: &ChildFacts, with_flow: &WithFlow) -> ChildFacts {
    ChildFacts {
        generation: Some(with_flow.approved.admission.generation),
        approval: Ok(with_flow.approved.clone()),
        runs_unattended: with_flow.runs_unattended,
        with_flow: None,
        ..child.clone()
    }
}

/// Every child the flow's tap would approve with it, read as approved, and those admissions with
/// the ones a sub-flow among them needs, each once, ordered by command ID: what
/// `admission.forecast` derives from.
pub fn with_flow_applied(children: &BTreeMap<String, ChildFacts>) -> ReadWithFlow {
    let mut applied = children.clone();
    let mut admissions = BTreeMap::new();
    for (id, child) in children {
        if let Some(with_flow) = approvable_with_flow(child) {
            applied.insert(id.clone(), approved_with_flow(child, with_flow));
            for admission in with_flow
                .below
                .iter()
                .chain([&with_flow.approved.admission])
            {
                admissions.insert(admission.command_id.clone(), admission.clone());
            }
        }
    }
    (applied, admissions.into_values().collect())
}

/// The first half of rule 2: `approve_children` names each child once, ordered by command ID,
/// each one the flow names or a sub-flow it lists needs approved beside it, and every one such a
/// sub-flow needs, at its current digests, with no approval in force that admits its
/// file, and approvable with the flow. Answers the children as the rest of the rules read them,
/// each listed one as approved, and the listed children's admissions.
fn check_approved_with(
    flow: &FlowFacts,
    children: &BTreeMap<String, ChildFacts>,
    at: &str,
    decided: &[ChildApproval],
) -> Result<ReadWithFlow, Box<ProtocolError>> {
    let at = &format!("{at}/approve_children");
    let named = rules::children_of(&flow.steps);
    let ordered = decided
        .windows(2)
        .all(|pair| pair[0].command_id < pair[1].command_id);
    // What the sub-flows the decision lists need approved beside them.
    let below: BTreeMap<&str, &Admission> = decided
        .iter()
        .filter_map(|listed| approvable_with_flow(children.get(&listed.command_id)?))
        .flat_map(|with_flow| &with_flow.below)
        .map(|admission| (admission.command_id.as_str(), admission))
        .collect();
    let lists = |id: &str| decided.iter().any(|child| child.command_id == id);
    if !ordered
        || decided.iter().any(|child| {
            !named.contains(&child.command_id) && !below.contains_key(child.command_id.as_str())
        })
        || below.keys().any(|id| !lists(id))
    {
        return Err(invalid(
            at,
            "The children approved with a flow are ones it names and those its sub-flows approved with it need, each once, ordered by command ID.",
        ));
    }
    let mut read = children.clone();
    let mut admissions = Vec::with_capacity(decided.len());
    for (index, listed) in decided.iter().enumerate() {
        let field = format!("{at}/{index}");
        let conflict = |current_revision: &str| {
            error::error(
                "revision_conflict",
                "The decision names digests that are not the child\u{2019}s current ones.",
                Some(&format!("{field}/executable_digest")),
                json!({"current_revision": current_revision}),
            )
        };
        if let Some(admission) = below.get(listed.command_id.as_str())
            && !named.contains(&listed.command_id)
        {
            if listed.executable_digest != admission.executable_digest
                || listed.schema_digest != admission.schema_digest
            {
                return Err(conflict(&admission.full_file_revision));
            }
            admissions.push((*admission).clone());
            continue;
        }
        let child = children.get(&listed.command_id).ok_or_else(|| {
            error::simple(
                "command_invalid",
                "The flow names a command no valid file holds.",
            )
        })?;
        if listed.executable_digest != child.executable_digest
            || listed.schema_digest != child.schema_digest
        {
            return Err(conflict(&child.full_file_revision));
        }
        if child.approval.is_ok() {
            return Err(invalid(
                &field,
                "This child is approved already, so the flow pins it as it is.",
            ));
        }
        let Some(with_flow) = approvable_with_flow(child) else {
            let mut refusal = match &child.approval {
                Err(refusal) => refusal.clone(),
                Ok(_) => error::simple("not_approved", "The child needs its own approval."),
            };
            refusal.field = Some(field);
            return Err(refusal);
        };
        read.insert(
            listed.command_id.clone(),
            approved_with_flow(child, with_flow),
        );
        admissions.push(with_flow.approved.admission.clone());
    }
    Ok((read, admissions))
}

/// Rule 2: the pins name each child once, ordered by ID, at its current digest and generation,
/// and each child's approval in force admits its file.
fn check_pins(
    flow: &FlowFacts,
    children: &BTreeMap<String, ChildFacts>,
    at: &str,
    decided: Option<&[Map<String, Value>]>,
) -> Result<Vec<ChildPin>, Box<ProtocolError>> {
    let at = &format!("{at}/children");
    let decided =
        decided.ok_or_else(|| invalid(at, "A flow\u{2019}s approval pins its children."))?;
    let pins: Vec<ChildPin> = decided
        .iter()
        .enumerate()
        .map(|(index, pin)| {
            serde_json::from_value(Value::Object(pin.clone())).map_err(|_| {
                invalid(
                    &format!("{at}/{index}"),
                    "A pin is a command ID, an executable digest and a generation.",
                )
            })
        })
        .collect::<Result<_, _>>()?;
    let named = rules::children_of(&flow.steps);
    if pins
        .iter()
        .map(|pin| pin.command_id.as_str())
        .ne(named.iter().map(String::as_str))
    {
        return Err(invalid(
            at,
            "The pins name each child the flow\u{2019}s steps name, once, ordered by command ID.",
        ));
    }
    for (index, pin) in pins.iter().enumerate() {
        let field = format!("{at}/{index}");
        let child = children.get(&pin.command_id).ok_or_else(|| {
            error::simple(
                "command_invalid",
                "The flow names a command no valid file holds.",
            )
        })?;
        if pin.executable_digest != child.executable_digest
            || Some(pin.generation) != child.generation
        {
            return Err(error::error(
                "revision_conflict",
                "The pin names a revision or generation of the child that is not its current one.",
                Some(&field),
                json!({"current_revision": child.full_file_revision}),
            ));
        }
        if let Err(refusal) = &child.approval {
            let mut refusal = refusal.clone();
            refusal.field = Some(field);
            return Err(refusal);
        }
    }
    Ok(pins)
}

/// Rule 3: one grant per step that takes one, in written order, each naming its step and child,
/// in the record schema's shape. Whether it is the derived grant is rule 4's.
fn check_grants(
    flow: &FlowFacts,
    at: &str,
    decided: Option<&[Map<String, Value>]>,
) -> Result<Vec<StepGrant>, Box<ProtocolError>> {
    let at = &format!("{at}/step_grants");
    let decided =
        decided.ok_or_else(|| invalid(at, "A flow\u{2019}s approval grants its steps."))?;
    let taking: Vec<&GrantStep> = flow
        .steps
        .iter()
        .filter(|step| step.takes_a_grant())
        .collect();
    let named = decided
        .iter()
        .map(|grant| grant.get("step").and_then(Value::as_str));
    if decided.len() != taking.len()
        || named
            .zip(&taking)
            .any(|(named, step)| named != Some(step.id.as_str()))
    {
        return Err(invalid(
            at,
            "One grant per call step and service but an offering one, in written order.",
        ));
    }
    let mut grants = Vec::with_capacity(taking.len());
    for (index, (decided, step)) in decided.iter().zip(taking).enumerate() {
        let field = |member: &str| format!("{at}/{index}{member}");
        let grant: StepGrant = serde_json::from_value(Value::Object(decided.clone()))
            .map_err(|_| invalid(&field(""), "A grant has the record schema\u{2019}s shape."))?;
        if grant.command_id != step.child {
            return Err(invalid(
                &field("/command_id"),
                "A grant names its step\u{2019}s child.",
            ));
        }
        grants.push(grant);
    }
    Ok(grants)
}

/// The rules a flow's approval adds to `decision.admit`'s, in their order: no composition
/// error, the pins, the grants' form, and each grant the derived one, within its child's policy
/// in force. No decision widens a child: a derived grant that
/// doesn't lie within its child is refused, and so is a decided one that isn't the derived one.
pub fn check(
    flow: &FlowFacts,
    children: &BTreeMap<String, ChildFacts>,
    decision: &FlowDecision<'_>,
    key: &[u8],
) -> Result<Checked, Box<ProtocolError>> {
    if flow.composition_error {
        return Err(error::simple(
            "command_invalid",
            "The flow doesn\u{2019}t fit the commands it names.",
        ));
    }
    let (read, approved_with) =
        check_approved_with(flow, children, decision.at, decision.approve_children)?;
    let children = &read;
    let pins = check_pins(flow, children, decision.at, decision.children)?;
    let grants = check_grants(flow, decision.at, decision.step_grants)?;
    let taking = flow.steps.iter().filter(|step| step.takes_a_grant());
    for (grant, step) in grants.iter().zip(taking) {
        let child = children.get(&step.child).ok_or_else(|| {
            error::simple(
                "command_invalid",
                "The flow names a command no valid file holds.",
            )
        })?;
        let Some((derived, exceeds)) = derived(step, child, key)? else {
            return Err(exceeds_child(grant, crate::gates::Exceeds::Policy));
        };
        if let Some(rule) = exceeds.or_else(|| rules::differs(grant, &derived)) {
            return Err(exceeds_child(grant, rule));
        }
    }
    let (effective_risk, unattended) = verdict_with(flow, children, &grants);
    Ok(Checked {
        approved_with,
        pins,
        grants,
        effective_risk,
        unattended,
    })
}
