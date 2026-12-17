//! The rules of a flow's approval as functions of values (`spec/policy/flows.md`): the grant
//! the runtime derives for each step from its child, the mixed scope the runtime derives for a step, the engine's verdict
//! of effective risk and unattended runs, and the conditions a child's new generation must meet
//! to carry a flow that pins it. Nothing here reads a file, the store or the clock, so the
//! policy fixtures drive these rules as the decisions do.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value as JsonValue;

use overcoil_engine::bind;
use overcoil_format::v2::{self, Person};
use overcoil_format::{Risk, RunSetting};
use overcoil_store::invocation::{MixedKind, MixedScope, Scope};
use overcoil_store::policy::{
    Policy, SecretGrant, StepGrant, Target, UnattendedReason, UnattendedReasonKind,
    UnattendedVerdict,
};

use crate::gates;

/// What a step is, which decides the policies its grant may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// A call step without `poll`.
    Call,
    /// A call step with `poll`: nobody answers a confirmation between its attempts.
    Poll,
    /// A scope's service: nobody answers a confirmation before its scope starts.
    Service,
}

/// Where a step's binding takes its value from, as the derived scope reads it.
#[derive(Debug, Clone, PartialEq)]
pub enum Bind {
    /// A value written in the flow block, which the scope holds exactly.
    Literal(JsonValue),
    /// Anything else: a flow input, an earlier step's output or deliverable, a fan-out item, a
    /// readiness value, a lease or a collection. Each is a dynamic edge.
    Dynamic,
}

/// One call step or service of a flow, in written order: each top-level step, and a scope's
/// services and then its inner steps after it.
#[derive(Debug, Clone, PartialEq)]
pub struct GrantStep {
    pub id: String,
    /// The child's command ID.
    pub child: String,
    pub kind: StepKind,
    pub person: Option<Person>,
    /// The child parameters the step binds, in written order.
    pub bindings: Vec<(String, Bind)>,
}

impl GrantStep {
    /// Whether the step takes a step grant: every call step and service but one that offers,
    /// which never dispatches its child.
    pub fn takes_a_grant(&self) -> bool {
        self.person != Some(Person::Offer)
    }

    /// Whether the step runs its child without a person: a call step or a service with no
    /// `person`, a detached step included.
    pub fn runs_without_a_person(&self) -> bool {
        self.person.is_none()
    }
}

/// The steps of a flow's block that name a child, in written order, read from the block alone.
pub fn grant_steps(flow: &v2::Command) -> Vec<GrantStep> {
    let v2::Run::Flow(block) = &flow.run else {
        return Vec::new();
    };
    let mut steps = Vec::new();
    for step in &block.graph.steps {
        match &step.body {
            v2::StepBody::Command(child) | v2::StepBody::Flow(child) => {
                steps.push(call_step(step, &child.id));
            }
            v2::StepBody::Scope(scope) => {
                for service in &scope.services {
                    steps.push(GrantStep {
                        id: service.id.name.clone(),
                        child: service.command.id.clone(),
                        kind: StepKind::Service,
                        person: None,
                        bindings: bindings(service.inputs.as_ref()),
                    });
                }
                for inner in &scope.steps {
                    if let v2::StepBody::Command(child) | v2::StepBody::Flow(child) = &inner.body {
                        steps.push(call_step(inner, &child.id));
                    }
                }
            }
        }
    }
    steps
}

fn call_step(step: &v2::FlowStep, child: &str) -> GrantStep {
    GrantStep {
        id: step.id.name.clone(),
        child: child.to_owned(),
        kind: if step.poll.is_some() {
            StepKind::Poll
        } else {
            StepKind::Call
        },
        person: step.person,
        bindings: bindings(step.inputs.as_ref()),
    }
}

fn bindings(inputs: Option<&v2::Inputs>) -> Vec<(String, Bind)> {
    inputs
        .iter()
        .flat_map(|inputs| &inputs.bindings)
        .map(|binding| {
            let bind = match &binding.source.form {
                v2::SourceForm::Literal(value) => Bind::Literal(value.clone()),
                _ => Bind::Dynamic,
            };
            (binding.parameter.name.clone(), bind)
        })
        .collect()
}

/// The children a flow's steps and services name, once each, ordered by command ID, as its pins
/// are.
pub fn children_of(steps: &[GrantStep]) -> Vec<String> {
    let mut children: Vec<String> = steps.iter().map(|step| step.child.clone()).collect();
    children.sort();
    children.dedup();
    children
}

/// The grant the runtime derives for a step from its child's policy in force
/// (`spec/policy/flows.md`, step grants): the person chooses none. A child whose run setting in
/// force is `automatic`, read through `spec/policy/policies.json`'s `recorded` table, gives
/// `allow_scoped` with the step's mixed scope; one that is `touch_id` gives `confirm`, or
/// `confirm_target` with the child's own target when the child's policy is `confirm_target`, so
/// the target it names is still shown. A service and a step with `poll` always derive
/// `allow_scoped`, since nobody answers a confirmation for them, so a `touch_id` child there
/// exceeds its policy and the flow is refused.
pub fn derive_grant(step: &GrantStep, child: &ChildPolicy, scope: MixedScope) -> StepGrant {
    let unattended = matches!(step.kind, StepKind::Service | StepKind::Poll);
    let automatic =
        gates::run_setting(child.policy, child.scope.as_ref(), true) == RunSetting::Automatic;
    let (policy, scope, target) = if unattended || automatic {
        (Policy::AllowScoped, Some(scope), None)
    } else if child.policy == Policy::ConfirmTarget {
        (Policy::ConfirmTarget, None, child.target.clone())
    } else {
        (Policy::Confirm, None, None)
    };
    StepGrant {
        command_id: step.child.clone(),
        policy,
        scope,
        step: step.id.clone(),
        target,
    }
}

/// The first member, in the order policy, scope, target, in which a grant a decision carries
/// differs from the one the runtime derives; none when they are the same.
pub fn differs(decided: &StepGrant, derived: &StepGrant) -> Option<gates::Exceeds> {
    if decided.policy != derived.policy {
        Some(gates::Exceeds::Policy)
    } else if decided.scope != derived.scope {
        Some(gates::Exceeds::Scope)
    } else if decided.target != derived.target {
        Some(gates::Exceeds::Target)
    } else {
        None
    }
}

/// Why a step's scope can't be derived: a literal the child's declaration refuses, which
/// composition reports as an error of the flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Underivable;

/// The mixed scope the runtime derives for a step from the flow block and the child's
/// declarations alone (`spec/policy/flows.md`, step grants): `exact` holds every parameter the
/// step binds to a literal and every one it leaves unbound at its declared default, each as a
/// prepared invocation binds it, a sensitive one as its commitment; `any_valid` names every
/// parameter the step binds from anything else, in the child's declaration order.
pub fn derive_scope(
    child_id: &str,
    params: &[v2::Parameter],
    bindings: &[(String, Bind)],
    key: &[u8],
) -> Result<MixedScope, Underivable> {
    let bound_as = |name: &str| {
        bindings
            .iter()
            .find(|(parameter, _)| parameter == name)
            .map(|(_, bind)| bind)
    };
    let mut held = Vec::new();
    let mut literals = BTreeMap::new();
    let mut any_valid = Vec::new();
    for param in params {
        match bound_as(param.name()) {
            Some(Bind::Literal(value)) => {
                literals.insert(param.name().to_owned(), value.clone());
                held.push(param.clone());
            }
            Some(Bind::Dynamic) => any_valid.push(param.name().to_owned()),
            None if bind::default_of_version_2(param).is_some() => held.push(param.clone()),
            None => {}
        }
    }
    let bound = bind::bind_version_2(&held, &literals).map_err(|_| Underivable)?;
    Ok(MixedScope {
        any_valid,
        exact: gates::committed_inputs(&crate::flows::inputs::as_bound(&bound), child_id, key),
        kind: MixedKind::Mixed,
    })
}

/// A child's policy in force: the policy, scope and target of its current generation and any
/// `run_policy` record after it, or of the generation a decision gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct ChildPolicy {
    pub policy: Policy,
    pub scope: Option<Scope>,
    pub target: Option<Target>,
}

impl ChildPolicy {
    /// The rule of `spec/policy/flows.md` a grant fails against this policy, none when it lies
    /// within it.
    pub fn exceeded_by(&self, grant: &StepGrant) -> Option<gates::Exceeds> {
        gates::exceeds(
            grant,
            &self.policy,
            self.scope.as_ref(),
            self.target.as_ref(),
        )
    }
}

/// A risk's place in the order `low`, `confirm`, `destructive`.
fn rank(risk: Risk) -> u8 {
    match risk {
        Risk::Low => 0,
        Risk::Confirm => 1,
        Risk::Destructive => 2,
    }
}

/// The higher of two risks.
pub fn higher(a: Risk, b: Risk) -> Risk {
    if rank(b) > rank(a) { b } else { a }
}

/// What the verdict reads of one step that names a child.
#[derive(Debug, Clone, PartialEq)]
pub struct VerdictStep {
    pub id: String,
    pub person: Option<Person>,
    /// The step's grant's policy, and whether the grant lies within its child's policy in
    /// force; none for a step with no grant, or one whose child has no approval in force.
    pub grant: Option<(Policy, bool)>,
    /// The child's effective risk: a command's `risk`, a sub-flow's own effective risk.
    pub child_risk: Risk,
    pub child_declares_sensitive: bool,
    pub child_is_flow: bool,
    /// For a sub-flow, whether it can run unattended itself.
    pub child_runs_unattended: bool,
    pub pin_holds: bool,
}

/// The engine's verdict for a flow (`spec/policy/flows.md`, effective risk and unattended runs):
/// its effective risk, the highest of its own `risk` and the effective risk of the child of every
/// step that runs without a person; and whether it can run unattended, with every reason it
/// can't, in written order of the steps and, for each step, in the order the reasons are listed.
pub fn verdict(flow_risk: Risk, steps: &[VerdictStep]) -> (Risk, UnattendedVerdict) {
    let mut effective = flow_risk;
    let mut reasons = Vec::new();
    for step in steps {
        let mut because = |reason| {
            reasons.push(UnattendedReason {
                reason,
                step: step.id.clone(),
            });
        };
        if step.person.is_none() {
            effective = higher(effective, step.child_risk);
            if !matches!(step.grant, Some((Policy::AllowScoped, true))) {
                because(UnattendedReasonKind::StepGrant);
            }
            if step.child_declares_sensitive {
                because(UnattendedReasonKind::SensitiveParameter);
            }
            if step.child_is_flow && !step.child_runs_unattended {
                because(UnattendedReasonKind::SubFlow);
            }
        }
        if step.person == Some(Person::Wait) {
            because(UnattendedReasonKind::WaitingStep);
        }
        if !step.pin_holds {
            because(UnattendedReasonKind::ChildChanged);
        }
    }
    (
        effective,
        UnattendedVerdict {
            eligible: reasons.is_empty(),
            reasons,
        },
    )
}

/// Whether any parameter of a declaration is `sensitive`.
pub fn declares_sensitive(params: &[v2::Parameter]) -> bool {
    params.iter().any(bind::is_sensitive_version_2)
}

/// The facts of a child that matter for trust (`spec/policy/flows.md`, re-acknowledging the
/// flows, condition 2), as one revision of it and the admission naming it hold them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustFacts {
    pub risk: Risk,
    /// The author's `effects`: a version 1 command's is the default, `local`; a flow has none.
    pub effects: Option<String>,
    /// The `exclusive` names, sorted.
    pub exclusive: Vec<String>,
    /// The profiles the admission names, by name in order.
    pub profiles: Vec<String>,
    /// The secret grants the admission names.
    pub secret_grants: Vec<SecretGrant>,
    /// How many warnings of each code `check` reports: the `format` area's advisories and the
    /// `environment` area's findings.
    pub check_findings: BTreeMap<String, u32>,
    /// Whether the revision is an agent routine as `check` detects one.
    pub agent_routine: bool,
    /// The SHA-256 of the Run block's source.
    pub run_block: String,
}

/// A trust-relevant fact, as `reacknowledgment_refused` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    Risk,
    Effects,
    Exclusive,
    Profiles,
    SecretGrants,
    CheckFindings,
    RunBlock,
}

impl Fact {
    /// The name `spec/policy/errors.json` gives the fact.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Risk => "risk",
            Self::Effects => "effects",
            Self::Exclusive => "exclusive",
            Self::Profiles => "profiles",
            Self::SecretGrants => "secret_grants",
            Self::CheckFindings => "check_findings",
            Self::RunBlock => "run_block",
        }
    }
}

/// The first trust-relevant fact that differs between a child as a flow pinned it and the child
/// as it is now approved, in the order condition 2 lists them; the Run block counts only when
/// either revision is an agent routine. Secret grants are compared as a set.
pub fn trust_change(pinned: &TrustFacts, now: &TrustFacts) -> Option<Fact> {
    let grants = |facts: &TrustFacts| {
        let mut grants: Vec<(String, String)> = facts
            .secret_grants
            .iter()
            .map(|grant| (grant.slot.clone(), grant.variable.clone()))
            .collect();
        grants.sort();
        grants
    };
    [
        (pinned.risk != now.risk, Fact::Risk),
        (pinned.effects != now.effects, Fact::Effects),
        (pinned.exclusive != now.exclusive, Fact::Exclusive),
        (pinned.profiles != now.profiles, Fact::Profiles),
        (grants(pinned) != grants(now), Fact::SecretGrants),
        (
            pinned.check_findings != now.check_findings,
            Fact::CheckFindings,
        ),
        (
            (pinned.agent_routine || now.agent_routine) && pinned.run_block != now.run_block,
            Fact::RunBlock,
        ),
    ]
    .into_iter()
    .find_map(|(changed, fact)| changed.then_some(fact))
}

/// Whether a step grant derived again from a flow and its child's new declarations keeps the
/// grant in force (`spec/policy/flows.md`, re-acknowledging the flows, condition 3): the same
/// policy and target; every member of the scope in force unchanged, an `any_valid` member still
/// `any_valid`; and no other member but an `exact` one for each parameter in `added`, the
/// parameters the new child adds that the step leaves unbound, each at its declared default.
pub fn keeps_grant(in_force: &StepGrant, derived: &StepGrant, added: &[String]) -> bool {
    if in_force.policy != derived.policy || in_force.target != derived.target {
        return false;
    }
    match (&in_force.scope, &derived.scope) {
        (None, None) => true,
        (Some(kept), Some(again)) => {
            kept.exact
                .iter()
                .all(|(name, value)| again.exact.get(name) == Some(value))
                && kept
                    .any_valid
                    .iter()
                    .all(|name| again.any_valid.contains(name))
                && again
                    .any_valid
                    .iter()
                    .all(|name| kept.any_valid.contains(name))
                && again
                    .exact
                    .keys()
                    .all(|name| kept.exact.contains_key(name) || added.contains(name))
        }
        _ => false,
    }
}

/// The grant a step takes again from a new child's declarations: the grant in force's policy and
/// target, and for `allow_scoped` the scope derived again.
pub fn derive_again(
    in_force: &StepGrant,
    params: &[v2::Parameter],
    bindings: &[(String, Bind)],
    key: &[u8],
) -> Result<StepGrant, Underivable> {
    let scope = match in_force.policy {
        Policy::AllowScoped => Some(derive_scope(&in_force.command_id, params, bindings, key)?),
        Policy::Confirm | Policy::ConfirmTarget => None,
    };
    Ok(StepGrant {
        scope,
        ..in_force.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_store::invocation::BoundValue;

    fn params() -> Vec<v2::Parameter> {
        serde_json::from_value(serde_json::json!([
            {"name": "root", "type": "path"},
            {"name": "days", "type": "integer", "default": 3},
            {"name": "note", "type": "text"},
            {"name": "token", "type": "text", "sensitive": true},
        ]))
        .unwrap()
    }

    #[test]
    fn a_scope_holds_literals_and_defaults_exactly_and_names_each_dynamic_edge() {
        let scope = derive_scope(
            "c",
            &params(),
            &[
                ("note".to_owned(), Bind::Literal(JsonValue::from("hi"))),
                ("root".to_owned(), Bind::Dynamic),
                ("token".to_owned(), Bind::Literal(JsonValue::from("s3cret"))),
            ],
            &[7; 32],
        )
        .unwrap();
        assert_eq!(scope.any_valid, vec!["root".to_owned()]);
        assert_eq!(scope.exact["days"], BoundValue::Integer(3));
        assert_eq!(scope.exact["note"], BoundValue::Text("hi".to_owned()));
        assert!(matches!(scope.exact["token"], BoundValue::Commitment(_)));
        assert!(!serde_json::to_string(&scope).unwrap().contains("s3cret"));
        assert_eq!(
            derive_scope(
                "c",
                &params(),
                &[("days".to_owned(), Bind::Literal(JsonValue::from("three")))],
                &[7; 32],
            ),
            Err(Underivable)
        );
    }

    #[test]
    fn a_step_derives_its_grant_from_its_childs_run_setting() {
        let step = |kind, person| GrantStep {
            id: "s".to_owned(),
            child: "c".to_owned(),
            kind,
            person,
            bindings: Vec::new(),
        };
        let scope = MixedScope {
            any_valid: vec!["root".to_owned()],
            exact: BTreeMap::new(),
            kind: MixedKind::Mixed,
        };
        let child = |policy, scope, target| ChildPolicy {
            policy,
            scope,
            target,
        };
        let automatic = child(Policy::AllowScoped, Some(Scope::AnyValid), None);
        let exact = child(
            Policy::AllowScoped,
            Some(Scope::Exact {
                inputs: BTreeMap::new(),
            }),
            None,
        );
        let touch_id = child(Policy::Confirm, None, None);
        let target = Target::Inputs {
            params: vec!["root".to_owned()],
        };
        let targeted = child(Policy::ConfirmTarget, None, Some(target.clone()));
        let derived = |kind, person, child: &ChildPolicy| {
            let grant = derive_grant(&step(kind, person), child, scope.clone());
            (grant.policy, grant.scope.is_some(), grant.target)
        };
        assert_eq!(
            derived(StepKind::Call, None, &automatic),
            (Policy::AllowScoped, true, None)
        );
        assert_eq!(
            derived(StepKind::Call, Some(Person::Wait), &automatic),
            (Policy::AllowScoped, true, None)
        );
        assert_eq!(
            derived(StepKind::Call, None, &exact),
            (Policy::AllowScoped, true, None)
        );
        assert_eq!(
            derived(StepKind::Call, Some(Person::Skip), &touch_id),
            (Policy::Confirm, false, None)
        );
        assert_eq!(
            derived(StepKind::Call, None, &targeted),
            (Policy::ConfirmTarget, false, Some(target))
        );
        for kind in [StepKind::Service, StepKind::Poll] {
            let grant = derive_grant(&step(kind, None), &touch_id, scope.clone());
            assert_eq!(grant.policy, Policy::AllowScoped);
            assert_eq!(touch_id.exceeded_by(&grant), Some(gates::Exceeds::Policy));
        }
        let grant = derive_grant(&step(StepKind::Call, None), &automatic, scope.clone());
        assert_eq!(differs(&grant, &grant), None);
        let asking = StepGrant {
            policy: Policy::Confirm,
            scope: None,
            ..grant.clone()
        };
        assert_eq!(differs(&asking, &grant), Some(gates::Exceeds::Policy));
        let narrower = StepGrant {
            scope: Some(MixedScope {
                any_valid: Vec::new(),
                ..scope.clone()
            }),
            ..grant.clone()
        };
        assert_eq!(differs(&narrower, &grant), Some(gates::Exceeds::Scope));
        assert!(!step(StepKind::Call, Some(Person::Offer)).takes_a_grant());
    }

    #[test]
    fn every_trust_relevant_fact_is_named_and_the_run_block_only_for_an_agent_routine() {
        let base = TrustFacts {
            risk: Risk::Low,
            effects: Some("local".to_owned()),
            exclusive: vec!["repo".to_owned()],
            profiles: vec!["local-bin".to_owned(), "tools".to_owned()],
            secret_grants: vec![
                SecretGrant {
                    slot: "a".to_owned(),
                    variable: "A".to_owned(),
                },
                SecretGrant {
                    slot: "b".to_owned(),
                    variable: "B".to_owned(),
                },
            ],
            check_findings: [("agent_write_mode".to_owned(), 1)].into(),
            agent_routine: false,
            run_block: "1".repeat(64),
        };
        let changed = |edit: &dyn Fn(&mut TrustFacts)| {
            let mut now = base.clone();
            edit(&mut now);
            trust_change(&base, &now)
        };
        assert_eq!(trust_change(&base, &base), None);
        assert_eq!(changed(&|f| f.risk = Risk::Confirm), Some(Fact::Risk));
        assert_eq!(
            changed(&|f| f.effects = Some("external".to_owned())),
            Some(Fact::Effects)
        );
        assert_eq!(changed(&|f| f.exclusive.clear()), Some(Fact::Exclusive));
        // Profiles are compared by name in order, secret grants as a set.
        assert_eq!(changed(&|f| f.profiles.reverse()), Some(Fact::Profiles));
        assert_eq!(changed(&|f| f.secret_grants.reverse()), None);
        assert_eq!(
            changed(&|f| {
                f.secret_grants.pop();
            }),
            Some(Fact::SecretGrants)
        );
        assert_eq!(
            changed(&|f| {
                f.check_findings.insert("agent_write_mode".to_owned(), 2);
            }),
            Some(Fact::CheckFindings)
        );
        assert_eq!(changed(&|f| f.run_block = "2".repeat(64)), None);
        assert_eq!(
            changed(&|f| {
                f.agent_routine = true;
                f.run_block = "2".repeat(64);
            }),
            Some(Fact::RunBlock)
        );
        assert_eq!(
            changed(&|f| {
                f.risk = Risk::Destructive;
                f.profiles.clear();
            }),
            Some(Fact::Risk)
        );
        let names: Vec<&str> = [
            Fact::Risk,
            Fact::Effects,
            Fact::Exclusive,
            Fact::Profiles,
            Fact::SecretGrants,
            Fact::CheckFindings,
            Fact::RunBlock,
        ]
        .iter()
        .map(|fact| fact.as_str())
        .collect();
        let registry: serde_json::Value =
            serde_json::from_str(include_str!("../../../../spec/policy/errors.json")).unwrap();
        let listed = registry["codes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|code| code["code"] == "reacknowledgment_refused")
            .unwrap()["details"]["properties"]["fact"]["enum"]
            .clone();
        assert_eq!(serde_json::json!(names), listed);
    }

    #[test]
    fn a_kept_grant_may_add_only_the_default_of_a_parameter_the_step_leaves_unbound() {
        let grant = StepGrant {
            command_id: "c".to_owned(),
            policy: Policy::AllowScoped,
            scope: Some(MixedScope {
                any_valid: vec!["root".to_owned()],
                exact: [("days".to_owned(), BoundValue::Integer(3))].into(),
                kind: MixedKind::Mixed,
            }),
            step: "s".to_owned(),
            target: None,
        };
        let mut added = grant.clone();
        if let Some(scope) = added.scope.as_mut() {
            scope
                .exact
                .insert("lang".to_owned(), BoundValue::Text("en".to_owned()));
        }
        assert!(keeps_grant(&grant, &grant, &[]));
        assert!(keeps_grant(&grant, &added, &["lang".to_owned()]));
        assert!(!keeps_grant(&grant, &added, &[]));
        let mut changed = grant.clone();
        if let Some(scope) = changed.scope.as_mut() {
            scope
                .exact
                .insert("days".to_owned(), BoundValue::Integer(4));
        }
        assert!(!keeps_grant(&grant, &changed, &[]));
        let mut fixed = grant.clone();
        if let Some(scope) = fixed.scope.as_mut() {
            scope.any_valid.clear();
            scope
                .exact
                .insert("root".to_owned(), BoundValue::Text("/tmp".to_owned()));
        }
        assert!(!keeps_grant(&grant, &fixed, &[]));
        let asking = StepGrant {
            policy: Policy::Confirm,
            scope: None,
            ..grant.clone()
        };
        assert!(!keeps_grant(&grant, &asking, &[]));
    }
}
