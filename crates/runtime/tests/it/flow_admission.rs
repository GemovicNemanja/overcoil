//! Composite admission (`spec/policy/flows.md`, `spec/policy/decisions.md`, flows; decision
//! 0020): a flow's approval with its pins, step grants and verdict, a child widened in the same
//! decision, the re-acknowledgment of the flows that pin a command, and the forecast of all of it.
//!
//! The policy manifests drive the rules as the runtime holds them, each world read into the
//! values the rules take:
//!
//! - `step-grants.json` through `gates::exceeds` and `gates::under_grant`, the step run's policy
//!   at dispatch, with coverage from `gates::covers`;
//! - `unattended.json` through `composite::rules::verdict`;
//! - `flow-admissions.json` through `composite::approve::check` and the presence rules of
//!   `presence::admission_condition` over the payloads the decision would append;
//! - `reacknowledgments.json` through `composite::carry::check`, the checks across the flows a
//!   decision names, with each flow's conditions taken from the world's facts in the order
//!   `spec/policy/flows.md` gives them, through `composite::rules::trust_change` and
//!   `composite::rules::keeps_grant` over grants this file writes for each derivation the world
//!   names;
//! - `forecasts.json` through `composite::forecast::flow_forecast` and
//!   `composite::carry::forecast`, every case but one compared with the whole result, each listed
//!   flow judged from the world's facts as above; the case that refuses an unknown command before
//!   its digests rests on `decision.admit`'s own rules over a catalogue, so the runtime test
//!   below drives it over the socket.
//!
//! The runtime tests below them approve flows over the real approval endpoint and run them. They
//! drive the runtime's own judgment of a flow it could re-acknowledge, every refusal reason and
//! every fact a command child can change among them, through `decision.admit` and
//! `admission.forecast`.

use crate::support;

use std::collections::BTreeMap;

use overcoil_engine::bind::{self, Bound, BoundInput};
use overcoil_fixtures::{Manifest, check_cases};
use overcoil_format::Risk;
use overcoil_format::v2::{self, Person};
use overcoil_protocol::decisions::{
    AdmissionDecision, AdmissionForecastParams, AdmissionForecastResult, ChildApprovalForecast,
    DecisionAdmitParams, FlowForecast,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::Source;
use overcoil_runtime::composite::approve::{
    self, Approved, ChildFacts, FlowDecision, FlowFacts, WithFlow,
};
use overcoil_runtime::composite::carry::{self, Appended};
use overcoil_runtime::composite::forecast::{self, Judgment};
use overcoil_runtime::composite::rules::{
    self, Bind, ChildPolicy, GrantStep, StepKind, TrustFacts, VerdictStep,
};
use overcoil_runtime::presence::{self, PresenceVerifier, RuleVerifier};
use overcoil_runtime::{error, gates, parse_params};
use overcoil_store::invocation::{BoundValue, Scope};
use overcoil_store::policy::{
    Admission, ExamplesBasis, FlowAdmission, PayloadKind, Policy, StepGrant, Target,
    UnattendedVerdict,
};
use serde_json::{Value, json};

#[cfg(test)]
mod helpers {
    use super::*;

    /// The commitment key the worlds' scopes are derived under; no world holds a sensitive
    /// value, so none of them reads it.
    pub const KEY: [u8; 32] = [9; 32];

    /// Assigns `value` at a JSON Pointer, the edit form of the policy manifests' worlds: the
    /// member is replaced, or added when its parent is an object without it.
    pub fn assign(document: &mut Value, pointer: &str, value: Value) -> Result<(), String> {
        if let Some(target) = document.pointer_mut(pointer) {
            *target = value;
            return Ok(());
        }
        let (parent, last) = pointer.rsplit_once('/').ok_or("not a pointer")?;
        match document.pointer_mut(parent) {
            Some(Value::Object(members)) => {
                members.insert(last.replace("~1", "/").replace("~0", "~"), value);
                Ok(())
            }
            _ => Err(format!("{pointer} names no member to set")),
        }
    }

    /// The world a case's `json` input names, its base with its edits applied in order.
    pub fn world(manifest: &Manifest, case: &overcoil_fixtures::Case) -> Result<Value, String> {
        let named = &case.input().ok_or("no input")?["json"]["world"];
        let base = named["base"].as_str().ok_or("no base")?;
        let mut built = manifest.document["worlds"]
            .get(base)
            .cloned()
            .ok_or_else(|| format!("no world {base}"))?;
        for edit in named["edits"].as_array().ok_or("no edits")? {
            let pointer = edit["set"].as_str().ok_or("an edit without set")?;
            assign(&mut built, pointer, edit["value"].clone())?;
        }
        Ok(built)
    }

    pub fn from<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, String> {
        serde_json::from_value(value.clone()).map_err(|e| format!("{value}: {e}"))
    }

    /// `decision`, as `decision.admit` reads it in the third entry of `readmit` when `readmitted`
    /// is set and as its own decision otherwise; a member the decision's shape doesn't have is
    /// the runtime's refusal at that member.
    pub fn admitted(
        decision: &Value,
        readmitted: bool,
    ) -> Result<AdmissionDecision, Box<ProtocolError>> {
        let params = if readmitted {
            let other = json!({
                "command_id": "00000000-0000-4000-8000-0000000000e1",
                "executable_digest": "1".repeat(64),
                "schema_digest": "2".repeat(64),
                "policy": "confirm",
                "scope": null,
                "target": null,
                "profiles": [],
                "secret_grants": []
            });
            json!({"decision": other, "readmit": [other, other, decision], "presence": null})
        } else {
            json!({"decision": decision, "presence": null})
        };
        let Value::Object(params) = params else {
            unreachable!("the parameters are an object");
        };
        parse_params::<DecisionAdmitParams>(&params)
            .map(|params| params.readmit.into_iter().nth(2).unwrap_or(params.decision))
    }

    /// A declaration map, parameter name to its declaration without the name, as version 2
    /// parameters in the map's order.
    pub fn params(declarations: &Value) -> Result<Vec<v2::Parameter>, String> {
        declarations
            .as_object()
            .ok_or("declarations are an object")?
            .iter()
            .map(|(name, declaration)| {
                let mut declaration = declaration.clone();
                assign(&mut declaration, "/name", json!(name))?;
                from(&declaration)
            })
            .collect()
    }

    pub fn person(value: &Value) -> Result<Option<Person>, String> {
        match value {
            Value::Null => Ok(None),
            other => from(other).map(Some),
        }
    }

    /// The approval in force a world's child has, as an admission whose members beside the
    /// ones the world gives are placeholders no rule reads.
    pub fn admission(child: &Value) -> Result<Admission, String> {
        Ok(Admission {
            buttons: None,
            command_id: from(&child["command_id"])?,
            executable_digest: from(&child["executable_digest"])?,
            full_file_revision: "8".repeat(64),
            generation: from(&child["generation"])?,
            policy: from(&child["policy"])?,
            profiles: from(&child["profiles"])?,
            root: "root_fixture".to_owned(),
            schema_digest: from(&child["schema_digest"])?,
            scope: from(&child["scope"])?,
            secret_grants: from(&child["secret_grants"])?,
            source: Source {
                root: "fixtures".to_owned(),
                path: "child.md".to_owned(),
            },
            target: from(&child["target"])?,
            examples: None,
            flow: None,
        })
    }

    /// The status a world gives a child's saved examples on its file, as the admission the
    /// flow's tap would append holds it before the decision's own rule reads it; none when it has
    /// none.
    pub fn examples_held(status: &Value) -> Result<Option<Box<ExamplesBasis>>, String> {
        if status.is_null() {
            return Ok(None);
        }
        Ok(Some(Box::new(ExamplesBasis {
            examples_revision: "e".repeat(64),
            status: from(status)?,
            verification_id: None,
            overridden: false,
        })))
    }

    /// A world's children, by command ID, as the approval reads them.
    pub fn children(world: &Value) -> Result<BTreeMap<String, ChildFacts>, String> {
        let mut children = BTreeMap::new();
        for child in world["children"]
            .as_object()
            .ok_or("children are an object")?
            .values()
        {
            let risk: Risk = from(&child["risk"])?;
            let approval = if child["revoked"] == true {
                Err(error::error(
                    "not_approved",
                    "revoked",
                    None,
                    json!({"reason": "revoked"}),
                ))
            } else if child["admits_file"] == false {
                Err(error::error(
                    "not_approved",
                    "changed",
                    None,
                    json!({"reason": "changed_since_approval"}),
                ))
            } else {
                Ok(Approved {
                    admission: admission(child)?,
                    policy: ChildPolicy {
                        policy: from(&child["policy"])?,
                        scope: from(&child["scope"])?,
                        target: from(&child["target"])?,
                    },
                })
            };
            let generation: u64 = from(&child["generation"])?;
            // A child whose approval doesn't admit its file and that needs no approval would get
            // its next generation from the flow's tap, recording the policy the world gives it.
            let with_flow = (approval.is_err() && child["needs_approval"] == false)
                .then(|| -> Result<WithFlow, String> {
                    Ok(WithFlow {
                        below: Vec::new(),
                        runs_unattended: true,
                        approved: Approved {
                            admission: Admission {
                                generation: generation + 1,
                                examples: examples_held(&child["examples_status"])?,
                                ..admission(child)?
                            },
                            policy: ChildPolicy {
                                policy: from(&child["policy"])?,
                                scope: from(&child["scope"])?,
                                target: from(&child["target"])?,
                            },
                        },
                    })
                })
                .transpose()?;
            let facts = ChildFacts {
                command_id: from(&child["command_id"])?,
                is_flow: child["kind"] == "flow",
                risk,
                effective_risk: risk,
                params: params(&child["params"])?,
                executable_digest: from(&child["executable_digest"])?,
                schema_digest: from(&child["schema_digest"])?,
                full_file_revision: child["full_file_revision"]
                    .as_str()
                    .map_or_else(|| "8".repeat(64), str::to_owned),
                generation: Some(generation),
                approval,
                without_approval: None,
                runs_unattended: true,
                with_flow,
            };
            children.insert(facts.command_id.clone(), facts);
        }
        Ok(children)
    }

    /// A world's flow, its steps naming each child by the key the world gives it.
    pub fn flow(world: &Value) -> Result<FlowFacts, String> {
        let flow = &world["flow"];
        let mut steps = Vec::new();
        for step in flow["steps"].as_array().ok_or("steps are an array")? {
            let name = step["command"].as_str().ok_or("command")?;
            let mut bindings = Vec::new();
            for (parameter, source) in step["inputs"].as_object().ok_or("inputs")? {
                let bind = match source {
                    Value::Object(form)
                        if form.contains_key("input") || form.contains_key("from") =>
                    {
                        Bind::Dynamic
                    }
                    literal => Bind::Literal(literal.clone()),
                };
                bindings.push((parameter.clone(), bind));
            }
            steps.push(GrantStep {
                id: from(&step["id"])?,
                child: from(&world["children"][name]["command_id"])?,
                kind: if step.get("poll").is_some() {
                    StepKind::Poll
                } else {
                    StepKind::Call
                },
                person: person(&step["person"])?,
                bindings,
            });
        }
        Ok(FlowFacts {
            command_id: from(&flow["command_id"])?,
            risk: from(&flow["risk"])?,
            composition_error: flow["composition_errors"] == true,
            steps,
        })
    }

    /// An error as a case's `code`, `details` and `field` name it; empty details are null.
    pub fn refusal(error: &ProtocolError) -> (Value, Value, Value) {
        let details = if error.details.is_empty() {
            Value::Null
        } else {
            Value::Object(error.details.clone())
        };
        (json!(error.code), details, json!(error.field))
    }

    pub fn expect_refusal(expected: &Value, error: &ProtocolError) -> Result<(), String> {
        let (code, details, field) = refusal(error);
        let wanted_field = expected.get("field").cloned().unwrap_or(Value::Null);
        if code == expected["code"] && details == expected["details"] && field == wanted_field {
            Ok(())
        } else {
            Err(format!(
                "refused with {code} {details} at {field}, expected {}",
                json!({"code": expected["code"], "details": expected["details"], "field": wanted_field})
            ))
        }
    }

    /// The bound inputs of a case, against its declarations.
    pub fn bound(declarations: &[v2::Parameter], inputs: &Value) -> Result<Bound, String> {
        let supplied = from(inputs)?;
        let bound = bind::bind_version_2(declarations, &supplied).map_err(|e| format!("{e:?}"))?;
        Ok(bound
            .into_iter()
            .filter_map(|(name, input)| {
                input.as_value().map(|value| {
                    (
                        name,
                        BoundInput {
                            value,
                            sensitive: input.sensitive,
                            defaulted: input.defaulted,
                        },
                    )
                })
            })
            .collect())
    }

    /// What a world's flow is judged by for a re-acknowledgment: its four conditions read from the
    /// world, the trust-relevant facts and the grants derived again through the runtime's rules.
    pub fn reacknowledgment_judge(
        world: &Value,
        flow: &Value,
        moved: &[String],
    ) -> Result<(), Box<ProtocolError>> {
        let id = flow["command_id"].as_str().unwrap_or_default();
        let refuse = |reason: &str, fact: Option<&str>| {
            let mut details = json!({"command_id": id, "reason": reason});
            if let Some(fact) = fact {
                details["fact"] = json!(fact);
            }
            Err(error::error(
                "reacknowledgment_refused",
                "refused",
                None,
                details,
            ))
        };
        if flow["otherwise_in_force"] != true {
            return refuse("flow_needs_review", None);
        }
        let child = &world["child"];
        if moved.iter().any(|moved| child["command_id"] == **moved) {
            let pinned: TrustFacts = from(&child["pinned"]["facts"]).unwrap();
            let approved: TrustFacts = from(&child["approved"]["facts"]).unwrap();
            if let Some(fact) = rules::trust_change(&pinned, &approved) {
                return refuse("trust_relevant_change", Some(fact.as_str()));
            }
        }
        if flow["composition_errors_with_the_new_child"] == true {
            return refuse("step_grants_changed", None);
        }
        // The grant in force passes a literal, an input and a default; derived again, it keeps them,
        // adds the default of a parameter the new child adds, or changes what the flow passes.
        let in_force: StepGrant = from(&json!({
            "step": "notify", "command_id": child["command_id"], "policy": "allow_scoped",
            "target": null,
            "scope": {"kind": "mixed", "exact": {"channel": "ops", "limit": 10}, "any_valid": ["message"]}
        }))
        .unwrap();
        let mut derived = in_force.clone();
        let mut added = Vec::new();
        if let Some(scope) = derived.scope.as_mut() {
            match flow["step_grants_derived_again"].as_str() {
                Some("add_defaults_of_unpassed_parameters") => {
                    scope
                        .exact
                        .insert("format".to_owned(), BoundValue::Text("plain".to_owned()));
                    added.push("format".to_owned());
                }
                Some("change_what_the_flow_passes") => {
                    scope
                        .exact
                        .insert("limit".to_owned(), BoundValue::Integer(20));
                }
                _ => {}
            }
        }
        if !rules::keeps_grant(&in_force, &derived, &added) {
            return refuse("step_grants_changed", None);
        }
        if flow["verdict"] != flow["verdict_with_the_new_child"] {
            return refuse("unattended_changed", None);
        }
        Ok(())
    }

    /// What a world's dependent flow is judged by in a forecast, read from its facts.
    pub fn forecast_judgment(flow: &Value) -> Result<Judgment, String> {
        let verdict = |value: &Value| -> Result<Option<(Risk, UnattendedVerdict)>, String> {
            match value {
                Value::Null => Ok(None),
                verdict => Ok(Some((
                    from(&verdict["effective_risk"])?,
                    from(&verdict["unattended"])?,
                ))),
            }
        };
        let id = &flow["command_id"];
        let before = verdict(&flow["verdict"])?.ok_or("a listed flow records its verdict")?;
        let after = verdict(&flow["verdict_with_the_new_child"])?;
        let refused = |reason: &str, fact: Option<&Value>| {
            let mut details = json!({"command_id": id, "reason": reason});
            if let Some(fact) = fact {
                details["fact"] = fact.clone();
            }
            Some(error::error(
                "reacknowledgment_refused",
                "refused",
                None,
                details,
            ))
        };
        let (refusal, after) = if flow["otherwise_in_force"] != true {
            (refused("flow_needs_review", None), None)
        } else if !flow["trust_relevant_change"].is_null() {
            (
                refused(
                    "trust_relevant_change",
                    Some(&flow["trust_relevant_change"]),
                ),
                None,
            )
        } else if flow["step_grants_derived_again"] != "equal" {
            (refused("step_grants_changed", None), None)
        } else if after.as_ref() != Some(&before) {
            (refused("unattended_changed", None), after)
        } else if flow["examples_status"]["status"] == "failed" {
            let examples = &flow["examples_status"];
            (
                Some(error::error(
                    "examples_failing",
                    "failed",
                    None,
                    json!({
                        "examples_revision": examples["examples_revision"],
                        "verification_id": examples["verification_id"],
                    }),
                )),
                after,
            )
        } else {
            (None, after)
        };
        Ok(Judgment {
            refusal,
            before,
            after,
        })
    }
}

use helpers::*;

/// `step-grants.json`: whether a grant lies within its child, the first rule it fails, the
/// policy, target and need for a confirmation a step run gets at dispatch, and the policy a call
/// step derives from that child.
#[test]
fn step_grants_lie_within_their_child_and_decide_a_step_runs_policy() {
    let manifest = Manifest::load("policy", "step-grants").unwrap();
    let declarations = params(&manifest.document["declarations"]).unwrap();
    check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        let expected = case.expected().ok_or("no expected")?;
        let child = &input["child"];
        let policy: Policy = from(&child["policy"])?;
        let scope: Option<Scope> = from(&child["scope"])?;
        let target: Option<Target> = from(&child["target"])?;
        let grant = StepGrant {
            command_id: "c".to_owned(),
            policy: from(&input["grant"]["policy"])?,
            scope: from(&input["grant"]["scope"])?,
            step: "s".to_owned(),
            target: from(&input["grant"]["target"])?,
        };
        let exceeded = gates::exceeds(&grant, &policy, scope.as_ref(), target.as_ref());
        let derived = rules::derive_grant(
            &GrantStep {
                id: "s".to_owned(),
                child: "c".to_owned(),
                kind: StepKind::Call,
                person: None,
                bindings: Vec::new(),
            },
            &ChildPolicy {
                policy,
                scope: scope.clone(),
                target: target.clone(),
            },
            grant
                .scope
                .clone()
                .unwrap_or(overcoil_store::invocation::MixedScope {
                    any_valid: Vec::new(),
                    exact: BTreeMap::new(),
                    kind: overcoil_store::invocation::MixedKind::Mixed,
                }),
        );
        let bound = bound(&declarations, &input["inputs"])?;
        let covered = policy == Policy::AllowScoped
            && scope
                .as_ref()
                .is_some_and(|scope| gates::covers(scope, &bound, "c", &KEY));
        let (policy, _, target, _, covered) = gates::under_grant(
            Some(&grant),
            (policy, scope, target, None, covered),
            &bound,
            "c",
            &KEY,
        );
        let found = json!({
            "lies_within": exceeded.is_none(),
            "reason": exceeded.map(gates::Exceeds::reason),
            "policy": policy,
            "target": target,
            "needs_confirmation": !covered,
            "derived_policy": derived.policy,
        });
        (found == *expected)
            .then_some(())
            .ok_or_else(|| format!("found {found}"))
    })
    .unwrap();
}

/// `unattended.json`: the effective risk and every reason a flow can't run unattended.
#[test]
fn the_unattended_verdict_lists_every_reason_in_written_order() {
    let manifest = Manifest::load("policy", "unattended").unwrap();
    check_cases(&manifest, |case| {
        let world = world(&manifest, case)?;
        let steps = world["steps"]
            .as_array()
            .ok_or("steps")?
            .iter()
            .map(|step| {
                Ok(VerdictStep {
                    id: from(&step["id"])?,
                    person: person(&step["person"])?,
                    grant: match &step["grant"] {
                        Value::Null => None,
                        grant => Some((from(&grant["policy"])?, grant["lies_within"] == true)),
                    },
                    child_risk: Risk::Low,
                    child_declares_sensitive: step["child_declares_sensitive"] == true,
                    child_is_flow: step["child_kind"] == "flow",
                    child_runs_unattended: step["child_runs_unattended"] != false,
                    pin_holds: step["pin_holds"] == true,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let (risk, verdict) = rules::verdict(from(&world["risk"])?, &steps);
        let found = json!({
            "effective_risk": risk,
            "eligible": verdict.eligible,
            "reasons": verdict.reasons,
        });
        let expected = case.expected().ok_or("no expected")?;
        (found == *expected)
            .then_some(())
            .ok_or_else(|| format!("found {found}"))
    })
    .unwrap();
}

/// `flow-admissions.json`: the rules a flow's approval adds, presence over what it would append,
/// and the admissions appended in order.
#[test]
fn a_flows_approval_follows_its_rules_in_order() {
    let manifest = Manifest::load("policy", "flow-admissions").unwrap();
    check_cases(&manifest, |case| {
        let world = world(&manifest, case)?;
        let expected = case.expected().ok_or("no expected")?;
        let flow = flow(&world)?;
        let children = children(&world)?;
        let checked = admitted(&world["decision"], false).and_then(|decision| {
            approve::check(
                &flow,
                &children,
                &FlowDecision {
                    at: "/params/decision",
                    policy: approve::policy_of(decision.policy),
                    children: decision.children.as_deref(),
                    step_grants: decision.step_grants.as_deref(),
                    approve_children: &decision.approve_children,
                },
                &KEY,
            )
            .map(|checked| (decision, checked))
        });
        let (decision, checked) = match checked {
            Ok(checked) => checked,
            Err(error) => return expect_refusal(expected, &error),
        };
        // The admissions it would append: each child approved with the flow, then the flow's
        // own; no decision widens a child.
        let mut appended: Vec<Admission> = checked.approved_with.clone();
        let flow_admission = Admission {
            command_id: flow.command_id.clone(),
            executable_digest: decision.executable_digest.clone(),
            schema_digest: decision.schema_digest.clone(),
            generation: 1,
            policy: approve::policy_of(decision.policy),
            scope: from(&Value::from(decision.scope.clone()))?,
            target: from(&Value::from(decision.target.clone()))?,
            profiles: Vec::new(),
            secret_grants: Vec::new(),
            flow: Some(Box::new(FlowAdmission {
                children: checked.pins.clone(),
                effective_risk: checked.effective_risk,
                step_grants: checked.grants.clone(),
                unattended: checked.unattended.clone(),
            })),
            ..admission(&world["children"]["list"])?
        };
        appended.push(flow_admission);
        // Every admission needs presence (`records.json`), so any decision that appends one does.
        let required =
            !appended.is_empty() && presence::requires_presence(PayloadKind::Admission, false);
        if required && world["presence"].is_null() {
            let refused = RuleVerifier
                .verify(None, None, &"0".repeat(64), 0)
                .err()
                .ok_or("an assertion that was never sent was accepted")?;
            let error = error::error(
                "presence_required",
                "presence",
                None,
                json!({"reason": refused.reason()}),
            );
            return expect_refusal(expected, &error);
        }
        let found: Vec<Value> = appended
            .iter()
            .map(|admission| json!({"kind": "admission", "command_id": admission.command_id}))
            .collect();
        (expected["accepted"] == true && json!(found) == expected["appended"])
            .then_some(())
            .ok_or_else(|| format!("accepted, appending {found:?}"))
    })
    .unwrap();
}

/// A flow's rules point into the entry of the decision they judge: each refusal of
/// `flow-admissions.json` at a member of `/params/decision` is at the same member of a `readmit`
/// entry when the flow is re-approved there.
#[test]
fn a_flows_refusals_point_into_its_own_entry() {
    let manifest = Manifest::load("policy", "flow-admissions").unwrap();
    let mut pointed = Vec::new();
    for case in &manifest.cases {
        let expected = case.expected().unwrap();
        let Some(field) = expected["field"].as_str() else {
            continue;
        };
        let world = world(&manifest, case).unwrap();
        let error = admitted(&world["decision"], true)
            .and_then(|decision| {
                approve::check(
                    &flow(&world).unwrap(),
                    &children(&world).unwrap(),
                    &FlowDecision {
                        at: "/params/readmit/2",
                        policy: approve::policy_of(decision.policy),
                        children: decision.children.as_deref(),
                        step_grants: decision.step_grants.as_deref(),
                        approve_children: &decision.approve_children,
                    },
                    &KEY,
                )
            })
            .unwrap_err();
        let member = field.strip_prefix("/params/decision/").unwrap();
        assert_eq!(
            error.field.as_deref(),
            Some(format!("/params/readmit/2/{member}").as_str()),
            "{}",
            case.name
        );
        pointed.push(member.split('/').next().unwrap().to_owned());
    }
    pointed.sort();
    pointed.dedup();
    assert_eq!(
        pointed,
        ["approve_children", "children", "step_grants", "widen"]
    );
}

/// `reacknowledgments.json`: the checks of `reacknowledge` in order, each flow named after the
/// child's own admission, the first failure refusing the whole decision.
#[test]
fn re_acknowledgments_follow_their_checks_up_the_chain() {
    let manifest = Manifest::load("policy", "reacknowledgments").unwrap();
    check_cases(&manifest, |case| {
        let world = world(&manifest, case)?;
        let expected = case.expected().ok_or("no expected")?;
        let flows = world["flows"].as_object().ok_or("flows")?;
        let child: String = from(&world["child"]["command_id"])?;
        let id_of = |name: &str| {
            flows[name]["command_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        let mut appended = vec![Appended::Head(child.clone())];
        for (index, name) in world["reacknowledge"]
            .as_array()
            .ok_or("reacknowledge")?
            .iter()
            .enumerate()
        {
            appended.push(Appended::Named {
                command_id: id_of(name.as_str().ok_or("a flow's name")?),
                field: format!("/params/decision/reacknowledge/{index}"),
            });
        }
        let by_id = |id: &str| flows.values().find(|flow| flow["command_id"] == id);
        let pins = |id: &str| {
            let flow = by_id(id)?;
            let mut pins: Vec<String> = flow["pins_flows"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .map(id_of)
                .collect();
            if !flow["pins_child_at"].is_null() {
                pins.push(child.clone());
            }
            Some(pins)
        };
        let range = 0..appended.len();
        let judged = carry::check(&appended, range, pins, |position, moved| {
            let flow = by_id(appended[position].command_id())
                .ok_or_else(|| error::simple("internal_error", "no flow"))?;
            reacknowledgment_judge(&world, flow, moved)?;
            Ok(appended[position].command_id().to_owned())
        });
        match judged {
            Ok(carried) => {
                let found: Vec<Value> = std::iter::once(child.clone())
                    .chain(carried)
                    .map(|id| json!({"kind": "admission", "command_id": id}))
                    .collect();
                (expected["accepted"] == true && json!(found) == expected["appended"])
                    .then_some(())
                    .ok_or_else(|| format!("accepted, appending {found:?}"))
            }
            Err(error) => expect_refusal(expected, &error),
        }
    })
    .unwrap();
}

/// `forecasts.json`: each step's scope, the grant derived from its child and the rule it fails,
/// the verdict, and the flows the decision could re-acknowledge up the chain, compared with the
/// whole result.
#[test]
fn a_forecast_derives_grants_and_re_acknowledgments() {
    let manifest = Manifest::load("policy", "forecasts").unwrap();
    check_cases(&manifest, |case| {
        if case.name == "an-unknown-command-is-refused-before-its-digests" {
            // `decision.admit`'s own rules over a catalogue: the runtime test below.
            return Ok(());
        }
        let world = world(&manifest, case)?;
        let expected = case.expected().ok_or("no expected")?;
        let flow = flow(&world)?;
        let children = children(&world)?;
        let Value::Object(forecast_params) = &world["forecast"] else {
            return Err("the forecast's parameters are an object".to_owned());
        };
        let params: AdmissionForecastParams = match parse_params(forecast_params) {
            Ok(params) => params,
            Err(error) => return expect_refusal(expected, &error),
        };
        let command_id = params.command_id.clone();
        let is_flow = command_id == flow.command_id;
        let forecasted = if is_flow {
            match forecast::flow_forecast(&flow, &children, &KEY) {
                Ok(forecasted) => Some(forecasted),
                Err(error) => return expect_refusal(expected, &error),
            }
        } else {
            None
        };
        // Every command by the name the world gives it: each child, and each flow a dependents
        // list holds; and the flows whose approval in force pins each command, in their order.
        let dependents = world["dependents"].as_object().ok_or("dependents")?;
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        for (name, child) in world["children"].as_object().ok_or("children")? {
            names.insert(name.clone(), from(&child["command_id"])?);
        }
        let entries: Vec<&Value> = dependents
            .values()
            .flat_map(|list| list.as_array().into_iter().flatten())
            .collect();
        for entry in &entries {
            names.insert(from(&entry["name"])?, from(&entry["command_id"])?);
        }
        let in_force = |list: &Value| -> Vec<String> {
            list.as_array()
                .into_iter()
                .flatten()
                .filter(|entry| entry["approval_in_force"] == true)
                .filter_map(|entry| entry["command_id"].as_str().map(str::to_owned))
                .collect()
        };
        let dependents_of = |id: &str| -> Vec<String> {
            names
                .iter()
                .filter(|(_, named)| named.as_str() == id)
                .filter_map(|(name, _)| dependents.get(name))
                .flat_map(in_force)
                .collect()
        };
        let pins_of = |id: &str| -> Vec<String> {
            dependents
                .iter()
                .filter(|(_, list)| in_force(list).iter().any(|flow| flow == id))
                .filter_map(|(name, _)| names.get(name).cloned())
                .collect()
        };
        let heads = vec![command_id.clone()];
        let mut failure = None;
        let mut lists = carry::forecast(
            &heads,
            is_flow.then_some(flow.command_id.as_str()),
            dependents_of,
            pins_of,
            |id, _, _| {
                let entry = entries
                    .iter()
                    .find(|entry| entry["command_id"] == id)
                    .map_or(Value::Null, |entry| (*entry).clone());
                forecast_judgment(&entry).unwrap_or_else(|message| {
                    failure = Some(message);
                    Judgment {
                        refusal: None,
                        before: (
                            Risk::Low,
                            UnattendedVerdict {
                                eligible: true,
                                reasons: Vec::new(),
                            },
                        ),
                        after: None,
                    }
                })
            },
        );
        if let Some(message) = failure {
            return Err(message);
        }
        let own = lists.pop().unwrap_or_default();
        let found = AdmissionForecastResult {
            command_id,
            flow: forecasted.map(|forecasted| FlowForecast {
                steps: forecasted.steps,
                approve_children: forecasted
                    .approved_with
                    .iter()
                    .map(|admission| ChildApprovalForecast {
                        command_id: admission.command_id.clone(),
                        executable_digest: admission.executable_digest.clone(),
                        schema_digest: admission.schema_digest.clone(),
                        generation: admission.generation,
                        examples: admission
                            .examples
                            .as_ref()
                            .map(|basis| forecast::examples_status(basis.status)),
                    })
                    .collect(),
                verdict: forecast::verdict_map(&forecasted.verdict),
            }),
            reacknowledgments: own.into_iter().map(forecast::entry).collect(),
        };
        let wanted: AdmissionForecastResult = from(&expected["result"])?;
        (found == wanted).then_some(()).ok_or_else(|| {
            format!(
                "found {}",
                serde_json::to_string(&found).unwrap_or_default()
            )
        })
    })
    .unwrap();
}

/// Flows approved over the real approval endpoint, as the app approves them, and run through the
/// debug-only entry that requests a flow's run.
#[cfg(test)]
#[cfg(debug_assertions)]
mod over_the_socket {
    use super::support::{
        BOUND, Client, FakeWatcher, Temp, answering, appended_and_consumed, exact_word, variant,
    };
    use super::*;
    use overcoil_format::{Document, parse_document};
    use overcoil_runtime::serve::{Running, start};
    use overcoil_runtime::watching::Change;
    use overcoil_store::open::Store;
    use overcoil_store::policy::Payload;
    use serde_json::Map;
    use std::sync::Arc;

    const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2c1";
    const PARENT: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2c2";

    /// A child's command ID from its suffix, as `support::variant` writes it.
    fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// A child printing the word it is given, or `format` around it.
    fn printing(suffix: &str, name: &str, format: &str) -> Vec<u8> {
        variant(
            suffix,
            name,
            &format!("[\"/usr/bin/printf\", \"{format}\", {{\"param\": \"word\"}}]"),
        )
    }

    /// A flow file with the ID `id`, declaring the text parameter `word`, and its `flow` block's
    /// steps.
    fn flow_file(id: &str, name: &str, risk: &str, block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: {risk}\n\
             timeout_seconds: 60\nparams:\n  - name: word\n    type: text\n    default: hello\n\
             ---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// A command step calling the child `suffix` with `word` bound to `binding`.
    fn step(name: &str, suffix: &str, binding: &str) -> String {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n    inputs: {{word: {binding}}}\n",
            child_id(suffix)
        )
    }

    /// A file's executable and parameter-schema digests, of either version.
    fn digests(bytes: &[u8]) -> (String, String) {
        let document = parse_document(bytes).document.unwrap();
        (document.executable_digest(), document.schema_digest())
    }

    fn pin(bytes: &[u8], generation: u64) -> Value {
        let document = parse_document(bytes).document.unwrap();
        let id = match &document {
            Document::V1(command) => command.frontmatter.id.clone(),
            Document::V2(command) => command.frontmatter.id.clone(),
        };
        json!({"command_id": id, "executable_digest": document.executable_digest(), "generation": generation})
    }

    /// The approval of a command's current file under `policy`, as the app decides it.
    fn decision(bytes: &[u8], policy: &str, scope: Value) -> Value {
        let (executable_digest, schema_digest) = digests(bytes);
        let document = parse_document(bytes).document.unwrap();
        let id = match &document {
            Document::V1(command) => command.frontmatter.id.clone(),
            Document::V2(command) => command.frontmatter.id.clone(),
        };
        json!({
            "command_id": id, "executable_digest": executable_digest,
            "schema_digest": schema_digest, "policy": policy, "scope": scope,
            "target": null, "profiles": [], "secret_grants": []
        })
    }

    /// A grant of `policy` for the step `step` of the child `suffix`.
    fn grant(step: &str, suffix: &str, policy: &str, scope: Value) -> Value {
        json!({"step": step, "command_id": child_id(suffix), "policy": policy, "target": null, "scope": scope})
    }

    fn mixed(exact: Value, any_valid: &[&str]) -> Value {
        json!({"kind": "mixed", "exact": exact, "any_valid": any_valid})
    }

    /// The app on the approval endpoint.
    async fn app(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    /// `decision.admit` of `decision` with the assertion the app obtains for it.
    async fn admit(app: &mut Client, decision: &Value) -> Map<String, Value> {
        let issued = app
            .call("decision.challenge", json!({"decision": decision}), None)
            .await;
        assert!(issued.ok, "{:?}", issued.error);
        let challenge = issued.result.unwrap()["challenge"].clone();
        let admitted = app
            .call(
                "decision.admit",
                json!({"decision": decision, "presence": answering(&challenge)}),
                None,
            )
            .await;
        assert!(admitted.ok, "{:?}", admitted.error);
        admitted.result.unwrap()
    }

    /// The refusal of `decision.admit` of `decision` with the assertion the app obtains for it,
    /// which appends nothing.
    async fn refused(app: &mut Client, temp: &Temp, decision: &Value) -> ProtocolError {
        let before = appended_and_consumed(temp);
        let issued = app
            .call("decision.challenge", json!({"decision": decision}), None)
            .await;
        let presence = match issued.result {
            Some(result) => answering(&result["challenge"]),
            None => Value::Null,
        };
        let answered = app
            .call(
                "decision.admit",
                json!({"decision": decision, "presence": presence}),
                None,
            )
            .await;
        assert_eq!(
            appended_and_consumed(temp),
            before,
            "a refusal appends nothing"
        );
        answered.error.expect("the decision is refused")
    }

    /// The current admission of a command, read from the store's records.
    fn admission_of(temp: &Temp, command_id: &str) -> Admission {
        let store: Store = temp.open_store();
        store
            .records()
            .unwrap()
            .into_iter()
            .filter_map(|record| match record.payload {
                Payload::Admission(admission) if admission.command_id == command_id => {
                    Some(admission)
                }
                _ => None,
            })
            .max_by_key(|admission| admission.generation)
            .unwrap()
    }

    fn inputs() -> Map<String, Value> {
        let mut inputs = Map::new();
        inputs.insert("word".to_owned(), Value::from("hi"));
        inputs
    }

    async fn run_flow(temp: &Temp, running: &Running, id: &str, request_id: &str) -> Value {
        let (run_id, state) = running
            .request_flow(&temp.credential().principal_id, id, &inputs(), request_id)
            .await
            .unwrap();
        if state != "queued" {
            return json!({"state": state, "run_id": run_id});
        }
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        Value::Object(client.wait_for_run(&run_id).await)
    }

    fn rejection(temp: &Temp, run_id: &Value) -> Value {
        let db = temp.db();
        let text: Option<String> = db
            .query_row(
                "SELECT rejection_json FROM runs WHERE run_id = ?1",
                [run_id.as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&text.unwrap_or_else(|| "null".to_owned())).unwrap()
    }

    /// The world every test starts from: the root, `say` approved for every valid input and
    /// `greet` approved for exactly `hi`, each through the store.
    fn world() -> (Temp, Vec<u8>, Vec<u8>) {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let say = printing("0001", "say", "%s");
        temp.write_command("say", &say);
        temp.admit(
            &mut store,
            "say.md",
            &say,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        let greet = printing("0002", "greet", "hello %s");
        temp.write_command("greet", &greet);
        temp.admit(
            &mut store,
            "greet.md",
            &greet,
            Policy::AllowScoped,
            Some(exact_word("hi")),
        );
        (temp, say, greet)
    }

    /// `ARCHITECTURE.md` §10.2, a flow runs only the children its approved file names: a flow approved
    /// on the approval endpoint, its grants the ones the forecast derives from its children and
    /// the approval needing presence, runs both steps from the debug entry, and from a client's `run.request`
    /// on the protocol endpoint, without asking anyone. Neither approval operation is reachable
    /// from the protocol endpoint.
    #[tokio::test]
    async fn a_flow_approved_on_the_approval_endpoint_runs_its_steps() {
        let (temp, say, greet) = world();
        let block = format!(
            "steps:\n{}{}result: [second]\n",
            step("first", "0001", "{input: word}"),
            step("second", "0002", "hi"),
        );
        let flow = temp.write_command("flow", &flow_file(FLOW, "two-steps", "low", &block));
        let running = start(temp.config()).await.unwrap();
        let mut app = app(&running).await;

        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        let asked = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        for op in ["admission.forecast", "decision.admit"] {
            let refused = local.call(op, asked.clone(), None).await;
            assert_eq!(
                refused.error.unwrap().code,
                "approval_channel_required",
                "{op}"
            );
        }
        let forecast = app.call("admission.forecast", asked.clone(), None).await;
        assert!(forecast.ok, "{:?}", forecast.error);
        let forecast = Value::Object(forecast.result.unwrap());
        let steps = &forecast["flow"]["steps"];
        assert_eq!(steps[0]["scope"], mixed(json!({}), &["word"]));
        assert_eq!(steps[1]["scope"], mixed(json!({"word": "hi"}), &[]));
        assert_eq!(
            steps[0]["grant"],
            grant("first", "0001", "allow_scoped", mixed(json!({}), &["word"]))
        );
        assert_eq!(
            steps[1]["grant"],
            grant(
                "second",
                "0002",
                "allow_scoped",
                mixed(json!({"word": "hi"}), &[])
            )
        );
        assert!(
            steps
                .as_array()
                .unwrap()
                .iter()
                .all(|step| step["exceeds"].is_null() && step.get("options").is_none())
        );
        assert!(forecast["flow"].get("widenings").is_none());
        assert_eq!(
            forecast["flow"]["verdict"],
            json!({"effective_risk": "low", "unattended": {"eligible": true, "reasons": []}})
        );
        assert_eq!(forecast["reacknowledgments"], json!([]));

        let mut approve = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        approve["children"] = json!([pin(&say, 1), pin(&greet, 1)]);
        approve["step_grants"] = json!([steps[0]["grant"], steps[1]["grant"]]);
        let before = appended_and_consumed(&temp);
        let unasserted = app
            .call(
                "decision.admit",
                json!({"decision": approve, "presence": null}),
                None,
            )
            .await
            .error
            .unwrap();
        assert_eq!(
            (unasserted.code.as_str(), &unasserted.details["reason"]),
            ("presence_required", &json!("missing"))
        );
        assert_eq!(appended_and_consumed(&temp), before);
        let admitted = admit(&mut app, &approve).await;
        assert_eq!(admitted["generation"], 1);
        assert!(!admitted.contains_key("appended"));
        let recorded = admission_of(&temp, FLOW);
        let granted = recorded.flow.unwrap();
        assert_eq!(
            serde_json::to_value(&granted.children).unwrap(),
            json!([pin(&say, 1), pin(&greet, 1)])
        );
        assert!(granted.unattended.eligible);
        assert_eq!(recorded.executable_digest, digests(&flow).0);

        let ran = run_flow(&temp, &running, FLOW, "f-1").await;
        assert_eq!(ran["state"], "succeeded", "{ran}");
        let requested = local
            .call(
                "run.request",
                json!({"command": FLOW, "inputs": inputs(), "expected_schema_digest": null}),
                Some("f-2"),
            )
            .await;
        assert!(requested.ok, "{:?}", requested.error);
        let requested = requested.result.unwrap();
        assert_eq!(requested["state"], "queued");
        let run_id = requested["run_id"].as_str().unwrap();
        assert_eq!(local.wait_for_run(run_id).await["state"], "succeeded");
        running.stop().await;
    }

    /// `ARCHITECTURE.md` §10.2, a flow's step grants are derived from its children's run settings, and no
    /// flow decision widens a child: the forecast derives each grant, naming the scope a dynamic
    /// edge into a child carried over for exactly `hi` exceeds, and the decision carrying those
    /// grants is refused with `step_grant_exceeds_child`, as is one whose grant is stricter than
    /// the derived one. A decision that widens the child and a forecast with step choices are
    /// refused at the member. Once the child itself is approved under its run setting, the same
    /// derivation lies within it, and the flow is approved pinning that generation and runs.
    #[tokio::test]
    async fn a_flows_grants_are_derived_from_its_children_and_never_widen_one() {
        let (temp, say, greet) = world();
        let block = format!(
            "steps:\n{}{}result: [second]\n",
            step("first", "0001", "hi"),
            step("second", "0002", "{input: word}"),
        );
        let flow = temp.write_command("flow", &flow_file(FLOW, "derived", "low", &block));
        let running = start(temp.config()).await.unwrap();
        let mut app = app(&running).await;

        let asked = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = app.call("admission.forecast", asked.clone(), None).await;
        let forecast = Value::Object(forecast.result.unwrap());
        let steps = &forecast["flow"]["steps"];
        let derived = json!([
            grant(
                "first",
                "0001",
                "allow_scoped",
                mixed(json!({"word": "hi"}), &[])
            ),
            grant(
                "second",
                "0002",
                "allow_scoped",
                mixed(json!({}), &["word"])
            ),
        ]);
        assert_eq!(json!([steps[0]["grant"], steps[1]["grant"]]), derived);
        assert_eq!(
            (&steps[0]["exceeds"], &steps[1]["exceeds"]),
            (&Value::Null, &json!("scope"))
        );
        let mut choosing = asked.clone();
        choosing["step_choices"] = json!([{"step": "first", "policy": "confirm", "target": null}]);
        let chose = app
            .call("admission.forecast", choosing, None)
            .await
            .error
            .unwrap();
        assert_eq!(
            (chose.code.as_str(), chose.field.as_deref()),
            ("invalid_params", Some("/params/step_choices"))
        );

        let mut approve = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        approve["children"] = json!([pin(&say, 1), pin(&greet, 1)]);
        approve["step_grants"] = derived.clone();
        let exceeds = refused(&mut app, &temp, &approve).await;
        assert_eq!(exceeds.code, "step_grant_exceeds_child");
        assert_eq!(
            Value::Object(exceeds.details),
            json!({"step": "second", "command_id": child_id("0002"), "reason": "scope"})
        );
        let mut stricter = approve.clone();
        stricter["step_grants"][0] = grant("first", "0001", "confirm", Value::Null);
        let differs = refused(&mut app, &temp, &stricter).await;
        assert_eq!(
            (differs.code.as_str(), Value::Object(differs.details)),
            (
                "step_grant_exceeds_child",
                json!({"step": "first", "command_id": child_id("0001"), "reason": "policy"})
            )
        );
        let mut widening = approve.clone();
        widening["widen"] = json!([decision(
            &greet,
            "allow_scoped",
            json!({"kind": "any_valid"})
        )]);
        let widen = refused(&mut app, &temp, &widening).await;
        assert_eq!(
            (widen.code.as_str(), widen.field.as_deref()),
            ("invalid_params", Some("/params/decision/widen"))
        );
        assert_eq!(
            admission_of(&temp, &child_id("0002")).generation,
            1,
            "no refusal approved the child"
        );

        // The child's own tap records its run setting, `automatic` for this low-risk file.
        admit(
            &mut app,
            &decision(&greet, "allow_scoped", json!({"kind": "any_valid"})),
        )
        .await;
        let forecast = app.call("admission.forecast", asked, None).await;
        let forecast = Value::Object(forecast.result.unwrap());
        assert_eq!(forecast["flow"]["steps"][1]["exceeds"], Value::Null);
        approve["children"] = json!([pin(&say, 1), pin(&greet, 2)]);
        let challenged = app
            .call("decision.challenge", json!({"decision": approve}), None)
            .await;
        let challenged = Value::Object(challenged.result.unwrap());
        assert!(challenged.get("widenings").is_none());
        let admitted = admit(&mut app, &approve).await;
        assert!(!admitted.contains_key("appended"));
        let recorded = admission_of(&temp, FLOW).flow.unwrap();
        assert_eq!(
            serde_json::to_value(&recorded.step_grants).unwrap(),
            derived
        );
        assert_eq!(
            serde_json::to_value(&recorded.children).unwrap(),
            json!([pin(&say, 1), pin(&greet, 2)])
        );

        let ran = run_flow(&temp, &running, FLOW, "f-1").await;
        assert_eq!(ran["state"], "succeeded", "{ran}");
        running.stop().await;
    }

    /// The runtime started with a watcher the test reports file changes through.
    async fn watched(temp: &Temp) -> (Running, Arc<FakeWatcher>) {
        let watcher = FakeWatcher::new();
        let mut config = temp.config();
        config.watcher = watcher.clone();
        let running = start(config).await.unwrap();
        watcher.until_watched(1).await;
        (running, watcher)
    }

    /// Writes a command file and waits until the catalogue serves it, its change reported as the
    /// platform would, within [`BOUND`].
    async fn edit(
        temp: &Temp,
        watcher: &FakeWatcher,
        app: &mut Client,
        name: &str,
        bytes: &[u8],
    ) -> Vec<u8> {
        temp.write_command(name, bytes);
        watcher.report(vec![Change::At(temp.root.clone())]);
        let revision = overcoil_format::full_file_revision(bytes);
        tokio::time::timeout(BOUND, async {
            loop {
                let shown = app
                    .call(
                        "command.show",
                        json!({"command": format!("fixtures/{name}.md")}),
                        None,
                    )
                    .await;
                if shown
                    .result
                    .is_some_and(|result| result["full_file_revision"] == revision)
                {
                    return bytes.to_vec();
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the catalogue never served {name}.md"))
    }

    /// The block of the flow [`approved_flow`] approves, its second step binding `second`.
    fn two_steps(second: &str) -> String {
        format!(
            "steps:\n{}{}result: [second]\n",
            step("first", "0001", "{input: word}"),
            step("second", "0002", second),
        )
    }

    /// A flow over `say` for every word and `greet` for exactly `hi`, approved on the approval
    /// endpoint with the flow and both its steps under `policy`, `allow_scoped` or `confirm`, in
    /// a watched runtime; with the app and `greet`'s bytes. Each step's grant is derived from its
    /// child, so for `confirm` both children are first approved again to ask, at generation 2.
    async fn approved_flow(policy: &str) -> (Temp, Running, Arc<FakeWatcher>, Client, Vec<u8>) {
        let (temp, say, greet) = world();
        let generation = match policy {
            "confirm" => {
                let mut store = temp.open_store();
                temp.admit(&mut store, "say.md", &say, Policy::Confirm, None);
                temp.admit(&mut store, "greet.md", &greet, Policy::Confirm, None);
                2
            }
            _ => 1,
        };
        // A flow approved to ask writes `run: touch_id`, which a new approval records as
        // `confirm`.
        let risk = match policy {
            "confirm" => "low\nrun: touch_id",
            _ => "low",
        };
        let flow = temp.write_command("flow", &flow_file(FLOW, "carried", risk, &two_steps("hi")));
        let (running, watcher) = watched(&temp).await;
        let mut app = app(&running).await;
        let scoped = policy == "allow_scoped";
        let scope = |exact: Value, any_valid: &[&str]| match scoped {
            true => mixed(exact, any_valid),
            false => Value::Null,
        };
        let mut approve = decision(&flow, policy, scope(json!({}), &[]));
        if scoped {
            approve["scope"] = json!({"kind": "any_valid"});
        }
        approve["children"] = json!([pin(&say, generation), pin(&greet, generation)]);
        approve["step_grants"] = json!([
            grant("first", "0001", policy, scope(json!({}), &["word"])),
            grant("second", "0002", policy, scope(json!({"word": "hi"}), &[])),
        ]);
        admit(&mut app, &approve).await;
        (temp, running, watcher, app, greet)
    }

    /// The approval of a command's current file under `policy` that names `flow` in
    /// `reacknowledge`.
    fn naming(bytes: &[u8], policy: &str, scope: Value, flow: &str) -> Value {
        let mut named = decision(bytes, policy, scope);
        named["reacknowledge"] = json!([{"command_id": flow}]);
        named
    }

    /// The flows `admission.forecast` lists a decision about a command could re-acknowledge.
    async fn listed_for(app: &mut Client, decided: &Value) -> Value {
        let mut asked = decided.clone();
        if let Some(members) = asked.as_object_mut() {
            members.remove("reacknowledge");
        }
        let forecast = app.call("admission.forecast", asked, None).await;
        assert!(forecast.ok, "{:?}", forecast.error);
        forecast.result.unwrap()["reacknowledgments"].clone()
    }

    /// The details of `reacknowledgment_refused` for `flow`.
    fn because(flow: &str, reason: &str, fact: Option<&str>) -> Value {
        let mut details = json!({"command_id": flow, "reason": reason});
        if let Some(fact) = fact {
            details["fact"] = json!(fact);
        }
        details
    }

    /// The details of the `reacknowledgment_refused` a decision gets, which appends nothing.
    async fn refused_for(app: &mut Client, temp: &Temp, decided: &Value) -> Value {
        let error = refused(app, temp, decided).await;
        assert_eq!(error.code, "reacknowledgment_refused", "{error:?}");
        Value::Object(error.details)
    }

    /// `ARCHITECTURE.md` §10.2, a changed child sends every flow that pins it back to review and
    /// re-acknowledging is offered only when its trust-relevant facts are unchanged: a new Run
    /// block of a child carries the flow when the decision names it, which needs presence; a
    /// new generation that names no flow leaves the flow refused with `child_changed`; and a new
    /// `risk` is refused whole, the child's own admission included.
    #[tokio::test]
    async fn a_childs_new_generation_carries_the_flows_the_decision_names() {
        let (temp, running, watcher, mut app, greet) = approved_flow("allow_scoped").await;

        // A fix to the child's Run block, which is no agent routine's.
        let fixed = edit(
            &temp,
            &watcher,
            &mut app,
            "say",
            &printing("0001", "say", "%s!"),
        )
        .await;
        let mut child = decision(&fixed, "allow_scoped", json!({"kind": "any_valid"}));
        let asked = child.clone();
        let forecast = app.call("admission.forecast", asked, None).await;
        let forecast = Value::Object(forecast.result.unwrap());
        assert_eq!(forecast["flow"], Value::Null);
        let carried = &forecast["reacknowledgments"][0];
        assert_eq!(
            (
                &carried["command_id"],
                &carried["code"],
                &carried["pins_flows"]
            ),
            (&json!(FLOW), &Value::Null, &json!([])),
            "{carried}"
        );
        assert_eq!(carried["before"], carried["after"]);

        child["reacknowledge"] = json!([{
            "command_id": FLOW, "reconnect_schedules": ["sch_01j8x3k9m2p4q6r8s0t2v4w6y8"]
        }]);
        let error = refused(&mut app, &temp, &child).await;
        assert_eq!(
            (error.code.as_str(), error.field.as_deref()),
            (
                "invalid_params",
                Some("/params/decision/reacknowledge/0/reconnect_schedules")
            ),
            "a re-acknowledgment reconnects no schedule: the flow's file carries its own"
        );
        child["reacknowledge"] = json!([{"command_id": FLOW}]);
        let before = appended_and_consumed(&temp);
        let unasserted = app
            .call(
                "decision.admit",
                json!({"decision": child, "presence": null}),
                None,
            )
            .await
            .error
            .unwrap();
        assert_eq!(unasserted.details["reason"], "missing");
        assert_eq!(appended_and_consumed(&temp), before);
        let admitted = admit(&mut app, &child).await;
        assert_eq!(admitted["generation"], 2);
        assert_eq!(admitted["appended"][0]["command_id"], FLOW);
        let reacknowledged = admission_of(&temp, FLOW);
        assert_eq!(reacknowledged.generation, 2);
        assert_eq!(
            serde_json::to_value(&reacknowledged.flow.unwrap().children).unwrap(),
            json!([pin(&fixed, 2), pin(&greet, 1)])
        );
        assert_eq!(
            run_flow(&temp, &running, FLOW, "f-1").await["state"],
            "succeeded"
        );

        // A new generation that names no flow sends it back to review.
        let again = edit(
            &temp,
            &watcher,
            &mut app,
            "say",
            &printing("0001", "say", "[%s]"),
        )
        .await;
        admit(
            &mut app,
            &decision(&again, "allow_scoped", json!({"kind": "any_valid"})),
        )
        .await;
        let stale = run_flow(&temp, &running, FLOW, "f-2").await;
        assert_eq!(stale["state"], "rejected", "{stale}");
        assert_eq!(
            rejection(&temp, &stale["run_id"])["details"]["reason"],
            "child_changed"
        );

        // A new risk can't carry it: the whole decision is refused.
        let risky = String::from_utf8(printing("0001", "say", "<%s>"))
            .unwrap()
            .replace("risk: low", "risk: confirm")
            .into_bytes();
        let risky = edit(&temp, &watcher, &mut app, "say", &risky).await;
        let mut reviewed = decision(&risky, "confirm", Value::Null);
        reviewed["reacknowledge"] = json!([{"command_id": FLOW}]);
        let error = refused(&mut app, &temp, &reviewed).await;
        assert_eq!(error.code, "reacknowledgment_refused", "{error:?}");
        assert_eq!(
            Value::Object(error.details),
            json!({"command_id": FLOW, "reason": "trust_relevant_change", "fact": "risk"})
        );
        assert_eq!(admission_of(&temp, &child_id("0001")).generation, 3);
        running.stop().await;
    }

    /// `decision.set_schedule_timing` with the assertion the app obtains for it: the refusal,
    /// the result, and the re-acknowledgments its challenge listed.
    async fn set_timing(
        app: &mut Client,
        decided: Value,
    ) -> (Option<ProtocolError>, Option<Map<String, Value>>, Value) {
        let issued = app
            .call(
                "decision.challenge",
                json!({"set_schedule_timing": decided}),
                None,
            )
            .await;
        let Some(issued) = issued.result else {
            return (issued.error, None, Value::Null);
        };
        let mut params = decided;
        params["presence"] = answering(&issued["challenge"]);
        let answered = app.call("decision.set_schedule_timing", params, None).await;
        (
            answered.error,
            answered.result,
            issued
                .get("reacknowledgments")
                .cloned()
                .unwrap_or(Value::Null),
        )
    }

    /// `decision.set_schedule_timing` for a child's schedule: the written file is the child's
    /// next generation, so a flow the decision names in `reacknowledge` is carried under the
    /// same one assertion, as `decision.admit` carries it, and the flow's pin moves to the
    /// written file; a decision that names no flow sends the flow back to review, and one naming
    /// a command that pins nothing is refused whole, with nothing written.
    #[tokio::test]
    async fn a_childs_new_timing_carries_the_flows_the_decision_names() {
        let (temp, running, watcher, mut app, greet) = approved_flow("allow_scoped").await;
        let say = std::fs::read(temp.root.join("say.md")).unwrap();
        let entries = json!([{
            "timing": {"kind": "daily", "times": ["09:00"], "time_zone": "UTC"},
            "inputs": {"word": "hi"},
        }]);
        let scheduled = edit(
            &temp,
            &watcher,
            &mut app,
            "say",
            &super::support::file_schedules::with_schedule(&say, &entries),
        )
        .await;
        admit(
            &mut app,
            &naming(
                &scheduled,
                "allow_scoped",
                json!({"kind": "any_valid"}),
                FLOW,
            ),
        )
        .await;
        let say_id = child_id("0001");
        let schedule_id = super::support::file_schedules::in_file_order(&temp, &say_id)[0].clone();
        let timing = |time: &str| json!({"kind": "daily", "times": [time], "time_zone": "UTC"});
        let decided = |time: &str, flows: Value| {
            let current = std::fs::read(temp.root.join("say.md")).unwrap();
            json!({
                "command_id": say_id, "schedule_id": schedule_id, "timing": timing(time),
                "expected_revision": overcoil_format::full_file_revision(&current),
                "reacknowledge": flows,
            })
        };
        let (error, result, carried) =
            set_timing(&mut app, decided("10:00", json!([{"command_id": FLOW}]))).await;
        assert_eq!(error, None);
        let result = result.unwrap();
        assert_eq!(carried[0]["payload"]["command_id"], FLOW, "{carried}");
        assert_eq!(result["generation"], 3);
        assert_eq!(result["appended"][0]["command_id"], FLOW);
        let written = std::fs::read(temp.root.join("say.md")).unwrap();
        let flow = admission_of(&temp, FLOW);
        assert_eq!(flow.generation, 3);
        assert_eq!(
            serde_json::to_value(&flow.flow.unwrap().children).unwrap(),
            json!([pin(&written, 3), pin(&greet, 1)])
        );
        assert_eq!(
            run_flow(&temp, &running, FLOW, "f-1").await["state"],
            "succeeded"
        );

        // A command that is no flow pinning it can't be named.
        let before = appended_and_consumed(&temp);
        let (error, _, _) = set_timing(
            &mut app,
            decided("11:00", json!([{"command_id": child_id("0002")}])),
        )
        .await;
        assert_eq!(
            error.map(|error| (error.code, error.details.get("reason").cloned())),
            Some((
                "reacknowledgment_refused".to_owned(),
                Some(json!("not_a_dependent"))
            ))
        );
        assert_eq!(std::fs::read(temp.root.join("say.md")).unwrap(), written);
        assert_eq!(appended_and_consumed(&temp), before);

        // Naming no flow sends it back to review.
        let (error, result, _) = set_timing(&mut app, decided("11:00", json!([]))).await;
        assert_eq!(error, None);
        assert_eq!(result.unwrap().get("appended"), None);
        let stale = run_flow(&temp, &running, FLOW, "f-2").await;
        assert_eq!(stale["state"], "rejected", "{stale}");
        assert_eq!(
            rejection(&temp, &stale["run_id"])["details"]["reason"],
            "child_changed"
        );
        running.stop().await;
    }

    /// Decision 0020: a child's new generation carries a sub-flow that pins it and the flow that
    /// pins the sub-flow, named in that order under one assertion; the parent's pin moves to the
    /// sub-flow's new generation. Named the other way round, the parent pins neither the child
    /// nor a flow named before it.
    #[tokio::test]
    async fn a_re_acknowledgment_carries_up_through_the_flows_that_pin_a_flow() {
        let (temp, say, _) = world();
        let inner = temp.write_command(
            "inner",
            &flow_file(
                FLOW,
                "inner",
                "low",
                &format!("steps:\n{}", step("first", "0001", "{input: word}")),
            ),
        );
        let outer = temp.write_command(
            "outer",
            &flow_file(
                PARENT,
                "outer",
                "low",
                &format!(
                    "steps:\n  - id: nested\n    flow: {{id: \"{FLOW}\"}}\n    inputs: {{word: {{input: word}}}}\n"
                ),
            ),
        );
        let (running, watcher) = watched(&temp).await;
        let mut app = app(&running).await;
        let mut sub_flow = decision(&inner, "allow_scoped", json!({"kind": "any_valid"}));
        sub_flow["children"] = json!([pin(&say, 1)]);
        sub_flow["step_grants"] = json!([grant(
            "first",
            "0001",
            "allow_scoped",
            mixed(json!({}), &["word"])
        )]);
        admit(&mut app, &sub_flow).await;
        let mut parent = decision(&outer, "allow_scoped", json!({"kind": "any_valid"}));
        parent["children"] = json!([pin(&inner, 1)]);
        parent["step_grants"] = json!([{
            "step": "nested", "command_id": FLOW, "policy": "allow_scoped", "target": null,
            "scope": mixed(json!({}), &["word"])
        }]);
        admit(&mut app, &parent).await;
        assert!(
            admission_of(&temp, PARENT)
                .flow
                .unwrap()
                .unattended
                .eligible
        );

        let fixed = edit(
            &temp,
            &watcher,
            &mut app,
            "say",
            &printing("0001", "say", "%s!"),
        )
        .await;
        let mut child = decision(&fixed, "allow_scoped", json!({"kind": "any_valid"}));
        let asked = child.clone();
        let forecast = Value::Object(
            app.call("admission.forecast", asked, None)
                .await
                .result
                .unwrap(),
        );
        let listed: Vec<(Value, Value, Value)> = forecast["reacknowledgments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                (
                    entry["command_id"].clone(),
                    entry["pins_flows"].clone(),
                    entry["code"].clone(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                (json!(FLOW), json!([]), Value::Null),
                (json!(PARENT), json!([FLOW]), Value::Null)
            ]
        );

        child["reacknowledge"] = json!([{"command_id": PARENT}, {"command_id": FLOW}]);
        let error = refused(&mut app, &temp, &child).await;
        assert_eq!(
            Value::Object(error.details),
            json!({"command_id": PARENT, "reason": "not_a_dependent"})
        );
        child["reacknowledge"] = json!([{"command_id": FLOW}, {"command_id": PARENT}]);
        let admitted = admit(&mut app, &child).await;
        let appended: Vec<&Value> = admitted["appended"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| &entry["command_id"])
            .collect();
        assert_eq!(appended, [&json!(FLOW), &json!(PARENT)]);
        let carried = admission_of(&temp, PARENT);
        assert_eq!(carried.generation, 2);
        assert_eq!(
            serde_json::to_value(&carried.flow.unwrap().children).unwrap(),
            json!([pin(&inner, 2)])
        );
        running.stop().await;
    }

    /// `ARCHITECTURE.md` §10.2, re-acknowledging is offered only when the trust-relevant facts are
    /// unchanged: a command child's new generation keeps the flow from re-acknowledgment when a
    /// `format` advisory is added, when it lists a profile, when it grants a secret, and when
    /// the store no longer holds the bytes of the revision the flow pinned, which shows no fact
    /// unchanged and names `risk`. The forecast says the same before the person decides.
    #[tokio::test]
    async fn a_changed_fact_of_a_command_child_keeps_its_flows_from_re_acknowledgment() {
        let (temp, running, watcher, mut app, _) = approved_flow("allow_scoped").await;
        let any_valid = || json!({"kind": "any_valid"});
        let eligible =
            json!({"effective_risk": "low", "unattended": {"eligible": true, "reasons": []}});

        // A URL in an argv literal is one more advisory `check` reports.
        let linked = edit(
            &temp,
            &watcher,
            &mut app,
            "say",
            &printing("0001", "say", "https://example.com/%s"),
        )
        .await;
        let decided = naming(&linked, "allow_scoped", any_valid(), FLOW);
        let findings = because(FLOW, "trust_relevant_change", Some("check_findings"));
        assert_eq!(
            listed_for(&mut app, &decided).await,
            json!([{
                "command_id": FLOW, "pins_flows": [], "code": "reacknowledgment_refused",
                "details": findings, "before": eligible, "after": null
            }])
        );
        assert_eq!(refused_for(&mut app, &temp, &decided).await, findings);

        // A profile the file now lists.
        let profiled = String::from_utf8(printing("0001", "say", "%s"))
            .unwrap()
            .replace("risk: low\n", "risk: low\nprofiles: [local-bin]\n")
            .into_bytes();
        let profiled = edit(&temp, &watcher, &mut app, "say", &profiled).await;
        let mut decided = naming(&profiled, "allow_scoped", any_valid(), FLOW);
        decided["profiles"] = json!([{"name": "local-bin", "revision": 1}]);
        assert_eq!(
            refused_for(&mut app, &temp, &decided).await,
            because(FLOW, "trust_relevant_change", Some("profiles"))
        );

        // A secret the file now names, which the new generation grants.
        let secreted = String::from_utf8(printing("0001", "say", "%s!"))
            .unwrap()
            .replace("risk: low\n", "risk: low\nenv:\n  TOKEN: {secret: token}\n")
            .into_bytes();
        let secreted = edit(&temp, &watcher, &mut app, "say", &secreted).await;
        let mut granting = naming(&secreted, "allow_scoped", any_valid(), FLOW);
        granting["secret_grants"] = json!([{"slot": "token", "variable": "TOKEN"}]);
        assert_eq!(
            refused_for(&mut app, &temp, &granting).await,
            because(FLOW, "trust_relevant_change", Some("secret_grants"))
        );
        let fixed = edit(
            &temp,
            &watcher,
            &mut app,
            "say",
            &printing("0001", "say", "%s!"),
        )
        .await;
        let plain = naming(&fixed, "allow_scoped", any_valid(), FLOW);

        // The same fix without the secret could carry the flow until the bytes the flow pinned
        // are gone, as retention drops them.
        assert_eq!(listed_for(&mut app, &plain).await[0]["code"], Value::Null);
        let pinned = overcoil_format::full_file_revision(&printing("0001", "say", "%s"));
        let db = temp.db();
        let dropped = db
            .execute(
                "UPDATE command_revisions SET source = NULL, source_expired_at = ?3
                 WHERE command_id = ?1 AND full_file_revision = ?2",
                rusqlite::params![child_id("0001"), pinned, super::support::NOW_MS],
            )
            .unwrap();
        assert_eq!(dropped, 1);
        assert_eq!(
            refused_for(&mut app, &temp, &plain).await,
            because(FLOW, "trust_relevant_change", Some("risk"))
        );
        running.stop().await;
    }

    /// The Run block of a child that is an agent routine is trust-relevant: rewording its prompt
    /// keeps the flow from re-acknowledgment.
    #[tokio::test]
    async fn an_agent_routines_run_block_is_trust_relevant() {
        let (temp, _, _) = world();
        let asking = |prompt: &str| {
            variant(
                "0003",
                "ask",
                &format!(
                    "[\"/usr/local/bin/claude\", \"-p\", \"{prompt}\", {{\"param\": \"word\"}}]"
                ),
            )
        };
        let ask = temp.write_command("ask", &asking("Say"));
        temp.admit(
            &mut temp.open_store(),
            "ask.md",
            &ask,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        let block = format!("steps:\n{}", step("ask", "0003", "{input: word}"));
        let flow = temp.write_command("flow", &flow_file(FLOW, "asking", "low", &block));
        let (running, watcher) = watched(&temp).await;
        let mut app = app(&running).await;
        let mut approve = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        approve["children"] = json!([pin(&ask, 1)]);
        approve["step_grants"] = json!([grant(
            "ask",
            "0003",
            "allow_scoped",
            mixed(json!({}), &["word"])
        )]);
        admit(&mut app, &approve).await;

        let reworded = edit(&temp, &watcher, &mut app, "ask", &asking("Echo")).await;
        assert_eq!(
            refused_for(
                &mut app,
                &temp,
                &naming(
                    &reworded,
                    "allow_scoped",
                    json!({"kind": "any_valid"}),
                    FLOW
                )
            )
            .await,
            because(FLOW, "trust_relevant_change", Some("run_block"))
        );
        running.stop().await;
    }

    /// The conditions after the facts: a child narrowed below the flow's grant, a flow whose
    /// saved examples failed their verification, and a flow whose own file changed since its
    /// approval are each refused for the flow, and the forecast lists each refusal.
    #[tokio::test]
    async fn a_flow_whose_grants_examples_or_file_changed_is_not_carried() {
        let (temp, running, watcher, mut app, _) = approved_flow("allow_scoped").await;
        let fixed = edit(
            &temp,
            &watcher,
            &mut app,
            "say",
            &printing("0001", "say", "%s!"),
        )
        .await;

        // Narrowed to asking by its file's `run: touch_id`, the child no longer admits the
        // flow's allow_scoped grant. The file then goes back to the fix.
        let asking = edit(
            &temp,
            &watcher,
            &mut app,
            "say",
            &super::support::touch_id(printing("0001", "say", "%s!")),
        )
        .await;
        assert_eq!(
            refused_for(
                &mut app,
                &temp,
                &naming(&asking, "confirm", Value::Null, FLOW)
            )
            .await,
            because(FLOW, "step_grants_changed", None)
        );
        let fixed = edit(&temp, &watcher, &mut app, "say", &fixed).await;

        // The flow's saved examples failed their verification of its current file.
        let case = temp.root.join("flow.examples").join("one");
        std::fs::create_dir_all(&case).unwrap();
        std::fs::write(
            case.join("example.json"),
            br#"{"overcoil_example": 1, "params": {}, "expect": []}"#,
        )
        .unwrap();
        // Until a verification, the flow's re-acknowledgment would record them unverified.
        let decided = naming(&fixed, "allow_scoped", json!({"kind": "any_valid"}), FLOW);
        let challenged = app
            .call("decision.challenge", json!({"decision": decided}), None)
            .await;
        let examples = Value::Object(challenged.result.unwrap())["reacknowledgments"][0]["payload"]
            ["examples"]
            .clone();
        assert_eq!(examples["status"], "unverified", "{examples}");
        let examples_revision = examples["examples_revision"].clone();
        let flow_bytes = flow_file(FLOW, "carried", "low", &two_steps("hi"));
        let record = json!({
            "overcoil_verification": 1, "verification_id": "ver_flow_examples",
            "command_id": FLOW,
            "full_file_revision": overcoil_format::full_file_revision(&flow_bytes),
            "executable_digest": digests(&flow_bytes).0,
            "examples_revision": examples_revision,
            "started_at": overcoil_store::instant::to_time(super::support::NOW_MS),
            "completed_at": overcoil_store::instant::to_time(super::support::NOW_MS + 1),
            "state": "failed", "cases": []
        });
        let record: overcoil_runtime::verification::VerificationRecord =
            serde_json::from_value(record).unwrap();
        let db = temp.db();
        db.execute(
            "INSERT INTO verifications (verification_id, command_id, principal_id, request_id,
                state, started_at, completed_at, full_file_revision, executable_digest,
                examples_revision, record_json)
             VALUES (?1, ?2, ?3, 'verify-flow', 'failed', ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                record.verification_id,
                FLOW,
                temp.credential().principal_id,
                super::support::NOW_MS,
                super::support::NOW_MS + 1,
                record.full_file_revision,
                record.executable_digest,
                record.examples_revision,
                serde_json::to_string(&record).unwrap(),
            ],
        )
        .unwrap();
        let failing =
            json!({"examples_revision": examples_revision, "verification_id": "ver_flow_examples"});
        let listed = listed_for(&mut app, &decided).await;
        assert_eq!(
            (&listed[0]["code"], &listed[0]["details"]),
            (&json!("examples_failing"), &failing),
            "{listed}"
        );
        assert_eq!(listed[0]["before"], listed[0]["after"]);
        let error = refused(&mut app, &temp, &decided).await;
        assert_eq!(
            (error.code.as_str(), Value::Object(error.details)),
            ("examples_failing", failing)
        );

        // The flow's own file changed since its approval.
        edit(
            &temp,
            &watcher,
            &mut app,
            "flow",
            &flow_file(FLOW, "carried", "low", &two_steps("hey")),
        )
        .await;
        let review = because(FLOW, "flow_needs_review", None);
        let listed = listed_for(&mut app, &decided).await;
        assert_eq!(
            (
                &listed[0]["code"],
                &listed[0]["details"],
                &listed[0]["after"]
            ),
            (&json!("reacknowledgment_refused"), &review, &Value::Null),
            "{listed}"
        );
        assert_eq!(refused_for(&mut app, &temp, &decided).await, review);
        running.stop().await;
    }

    /// `approval.reacknowledge_flows_with_child` false sends each flow to its own review: the
    /// line applies on save, the forecast lists the flow refused with `flow_needs_review` and a
    /// decision naming it is refused. The flow's own looser value changes nothing until the
    /// person approves it with presence; then the child's approval carries the flow again.
    #[tokio::test]
    async fn the_approval_settings_can_send_a_flow_to_its_own_review() {
        use crate::settings_safety::helpers as settings;
        let (temp, running, watcher, mut app, greet) = approved_flow("allow_scoped").await;
        settings::started(&temp, &mut app).await;
        let pages = settings::save(
            &temp,
            &mut app,
            "approval:\n  reacknowledge_flows_with_child: false\n",
        )
        .await;
        assert!(
            pages.is_empty(),
            "a stricter line applies on save: {pages:?}"
        );
        let fixed = edit(
            &temp,
            &watcher,
            &mut app,
            "say",
            &printing("0001", "say", "%s!"),
        )
        .await;
        let decided = naming(&fixed, "allow_scoped", json!({"kind": "any_valid"}), FLOW);
        let review = because(FLOW, "flow_needs_review", None);
        let listed = listed_for(&mut app, &decided).await;
        assert_eq!(
            (&listed[0]["code"], &listed[0]["details"]),
            (&json!("reacknowledgment_refused"), &review),
            "{listed}"
        );
        assert_eq!(refused_for(&mut app, &temp, &decided).await, review);

        let pages = settings::save(
            &temp,
            &mut app,
            &format!(
                "approval:\n  reacknowledge_flows_with_child: false\ncommands:\n  \"{FLOW}\":\n    approval:\n      reacknowledge_flows_with_child: true\n"
            ),
        )
        .await;
        assert_eq!(pages.len(), 1, "{pages:?}");
        assert_eq!(
            refused_for(&mut app, &temp, &decided).await,
            review,
            "the line alone changes nothing"
        );
        let approved = settings::approve(&mut app, &pages[0]["page_id"]).await;
        assert!(approved.ok, "{:?}", approved.error);
        let listed = listed_for(&mut app, &decided).await;
        assert_eq!(listed[0]["code"], Value::Null, "{listed}");
        let admitted = admit(&mut app, &decided).await;
        assert_eq!(admitted["appended"][0]["command_id"], FLOW);
        assert_eq!(
            serde_json::to_value(&admission_of(&temp, FLOW).flow.unwrap().children).unwrap(),
            json!([pin(&fixed, 2), pin(&greet, 1)])
        );
        running.stop().await;
    }

    /// A sub-flow approved again after its child was approved to ask derives a step grant that
    /// asks, so it no longer runs unattended and the flow that pins it would lose its own
    /// unattended runs: the forecast lists the verdict after, and the decision is refused with
    /// `unattended_changed`.
    #[tokio::test]
    async fn a_sub_flow_that_no_longer_runs_unattended_changes_its_parents_verdict() {
        let (temp, say, _) = world();
        let inner = temp.write_command(
            "inner",
            &flow_file(
                FLOW,
                "inner",
                "low",
                &format!("steps:\n{}", step("first", "0001", "{input: word}")),
            ),
        );
        let outer = temp.write_command(
            "outer",
            &flow_file(
                PARENT,
                "outer",
                "low",
                &format!(
                    "steps:\n  - id: nested\n    flow: {{id: \"{FLOW}\"}}\n    inputs: {{word: {{input: word}}}}\n"
                ),
            ),
        );
        let running = start(temp.config()).await.unwrap();
        let mut app = app(&running).await;
        let sub_flow = |policy: &str, scope: Value, generation: u64| {
            let mut sub_flow = decision(&inner, "allow_scoped", json!({"kind": "any_valid"}));
            sub_flow["children"] = json!([pin(&say, generation)]);
            sub_flow["step_grants"] = json!([grant("first", "0001", policy, scope)]);
            sub_flow
        };
        admit(
            &mut app,
            &sub_flow("allow_scoped", mixed(json!({}), &["word"]), 1),
        )
        .await;
        let mut parent = decision(&outer, "allow_scoped", json!({"kind": "any_valid"}));
        parent["children"] = json!([pin(&inner, 1)]);
        parent["step_grants"] = json!([{
            "step": "nested", "command_id": FLOW, "policy": "allow_scoped", "target": null,
            "scope": mixed(json!({}), &["word"])
        }]);
        admit(&mut app, &parent).await;
        running.stop().await;
        // The child approved again to ask, through the store with the runtime stopped.
        {
            let mut store = temp.open_store();
            temp.admit(&mut store, "say.md", &say, Policy::Confirm, None);
        }
        let running = start(temp.config()).await.unwrap();
        let mut app = self::app(&running).await;

        let asked = decision(&inner, "allow_scoped", json!({"kind": "any_valid"}));
        let unattended = because(PARENT, "unattended_changed", None);
        assert_eq!(
            listed_for(&mut app, &asked).await,
            json!([{
                "command_id": PARENT, "pins_flows": [], "code": "reacknowledgment_refused",
                "details": unattended,
                "before": {"effective_risk": "low", "unattended": {"eligible": true, "reasons": []}},
                "after": {"effective_risk": "low", "unattended": {
                    "eligible": false, "reasons": [{"reason": "sub_flow", "step": "nested"}]
                }}
            }])
        );
        let mut asking = sub_flow("confirm", Value::Null, 2);
        asking["reacknowledge"] = json!([{"command_id": PARENT}]);
        assert_eq!(refused_for(&mut app, &temp, &asking).await, unattended);
        running.stop().await;
    }

    /// Re-acknowledging a flow needs presence, as every approval does: a child's fix naming a
    /// flow whose grants all ask is refused without an assertion and appended with one, and so
    /// is the same approval naming no flow.
    #[tokio::test]
    async fn re_acknowledging_a_flow_needs_presence_whatever_the_conditions() {
        let (temp, running, watcher, mut app, _) = approved_flow("confirm").await;
        let fixed = edit(
            &temp,
            &watcher,
            &mut app,
            "say",
            &printing("0001", "say", "%s!"),
        )
        .await;
        let decided = naming(&fixed, "allow_scoped", json!({"kind": "any_valid"}), FLOW);
        let before = appended_and_consumed(&temp);
        let unasserted = app
            .call(
                "decision.admit",
                json!({"decision": decided, "presence": null}),
                None,
            )
            .await
            .error
            .unwrap();
        assert_eq!(
            (unasserted.code.as_str(), &unasserted.details["reason"]),
            ("presence_required", &json!("missing"))
        );
        assert_eq!(appended_and_consumed(&temp), before);
        let admitted = admit(&mut app, &decided).await;
        assert_eq!(admitted["appended"][0]["command_id"], FLOW);

        let alone = decision(&fixed, "allow_scoped", json!({"kind": "any_valid"}));
        let unasserted = app
            .call(
                "decision.admit",
                json!({"decision": alone, "presence": null}),
                None,
            )
            .await
            .error
            .unwrap();
        assert_eq!(unasserted.details["reason"], "missing");
        let admitted = admit(&mut app, &alone).await;
        assert_eq!(admitted["generation"], 4);
        running.stop().await;
    }

    /// The members a decision carries only for a flow, and a secret granted to a flow, are
    /// refused before anything is appended; a service is approved as a version 2 work command
    /// is, for the flows that run it in a scope; and the flow, whose child is a version 2 work
    /// command, is then approved.
    #[tokio::test]
    async fn a_decision_refuses_what_its_command_does_not_take() {
        let (temp, say, _) = world();
        let service = overcoil_fixtures::spec_text("format/fixtures/files/service-command.md")
            .unwrap()
            .into_bytes();
        temp.write_command("serve", &service);
        // A version 2 work command, approved through the store.
        let typed = overcoil_fixtures::spec_text("format/fixtures/files/base-2.md")
            .unwrap()
            .into_bytes();
        temp.write_command("typed", &typed);
        let (executable_digest, schema_digest) = digests(&typed);
        let typed_id = "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102";
        {
            let mut store = temp.open_store();
            store
                .append(
                    Payload::Admission(Admission {
                        buttons: None,
                        command_id: typed_id.to_owned(),
                        executable_digest,
                        full_file_revision: overcoil_format::full_file_revision(&typed),
                        generation: 1,
                        policy: Policy::AllowScoped,
                        profiles: Vec::new(),
                        root: temp.root_id.clone(),
                        schema_digest,
                        scope: Some(Scope::AnyValid),
                        secret_grants: Vec::new(),
                        source: Source {
                            root: "fixtures".to_owned(),
                            path: "typed.md".to_owned(),
                        },
                        target: None,
                        examples: None,
                        flow: None,
                    }),
                    super::support::NOW_MS,
                )
                .unwrap();
        }
        let block = format!(
            "steps:\n  - id: typed\n    command: {{id: \"{typed_id}\"}}\n    inputs: {{word: hi}}\n"
        );
        let flow = temp.write_command("flow", &flow_file(FLOW, "typed-step", "low", &block));
        let running = start(temp.config()).await.unwrap();
        let mut app = app(&running).await;

        let mut plain = decision(&say, "confirm", Value::Null);
        plain["children"] = json!([]);
        let error = refused(&mut app, &temp, &plain).await;
        assert_eq!(error.field.as_deref(), Some("/params/decision/children"));

        let mut approve = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = app.call("admission.forecast", approve.clone(), None).await;
        let derived = forecast.result.unwrap()["flow"]["steps"][0]["grant"].clone();
        assert_eq!(
            (&derived["command_id"], &derived["policy"]),
            (&json!(typed_id), &json!("allow_scoped"))
        );
        approve["children"] = json!([pin(&typed, 1)]);
        approve["step_grants"] = json!([derived]);
        let mut granting = approve.clone();
        granting["secret_grants"] = json!([{"slot": "token", "variable": "TOKEN"}]);
        let error = refused(&mut app, &temp, &granting).await;
        assert_eq!(
            (error.code.as_str(), error.field.as_deref()),
            ("invalid_params", Some("/params/decision/secret_grants"))
        );
        let served = admit(
            &mut app,
            &decision(&service, "allow_scoped", json!({"kind": "any_valid"})),
        )
        .await;
        assert_eq!(served["generation"], 1);
        let admitted = admit(&mut app, &approve).await;
        assert_eq!(admitted["generation"], 1);
        running.stop().await;
    }

    /// The forecast's refusals, checked as `decision.admit` checks them: an unknown command
    /// before its digests (the `forecasts.json` case the rules alone can't reach), a step choice
    /// naming no step, and step choices for a command that is no flow.
    #[tokio::test]
    async fn a_forecast_refuses_what_decision_admit_would() {
        let manifest = Manifest::load("policy", "forecasts").unwrap();
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == "an-unknown-command-is-refused-before-its-digests")
            .unwrap();
        let expected = case.expected().unwrap();
        let (temp, say, _) = world();
        let block = format!("steps:\n{}", step("first", "0001", "{input: word}"));
        let flow = temp.write_command("flow", &flow_file(FLOW, "forecast", "low", &block));
        let running = start(temp.config()).await.unwrap();
        let mut app = app(&running).await;
        let mut unknown = decision(&flow, "confirm", Value::Null);
        unknown["command_id"] = json!("00000000-0000-4000-8000-0000000000ff");
        unknown["executable_digest"] = json!("0".repeat(64));
        let refused = app
            .call("admission.forecast", unknown, None)
            .await
            .error
            .unwrap();
        expect_refusal(expected, &refused).unwrap();

        let mut plain = decision(&say, "allow_scoped", json!({"kind": "any_valid"}));
        plain["step_choices"] = json!([{"step": "first", "policy": "confirm", "target": null}]);
        let refused = app
            .call("admission.forecast", plain, None)
            .await
            .error
            .unwrap();
        assert_eq!(refused.field.as_deref(), Some("/params/step_choices"));
        running.stop().await;
    }

    /// A runtime that can start runs without approval, watched so a test can edit a file, and
    /// the fake that counts what it started without approval.
    async fn starting_unapproved(
        temp: &Temp,
    ) -> (
        Running,
        Arc<FakeWatcher>,
        Arc<super::support::FakeUnapproved>,
    ) {
        let watcher = FakeWatcher::new();
        let fake = super::support::FakeUnapproved::new();
        let mut config = temp.config();
        config.watcher = watcher.clone();
        config.unapproved =
            Some(Arc::clone(&fake) as Arc<dyn overcoil_runtime::unapproved::Platform>);
        let running = start(config).await.unwrap();
        watcher.until_watched(1).await;
        (running, watcher, fake)
    }

    /// Decision 0065: a flow without approval whose child is a `bash` block needs approval while no
    /// command's bundle can be signed, and the next request tries to sign one again, so it runs
    /// once one can be.
    #[tokio::test]
    async fn a_flow_with_a_bash_child_runs_without_approval_once_a_bundle_can_be_signed() {
        let (temp, _, _) = world();
        let child = String::from_utf8(printing("0006", "by-bash", "%s"))
            .unwrap()
            .replace("```argv", "```bash")
            .replace(
                "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
                "printf '%s' \"$OC_PARAM_WORD\"",
            );
        assert!(child.contains("```bash\nprintf"), "{child}");
        temp.write_command("by-bash", child.as_bytes());
        let block = format!("steps:\n{}", step("only", "0006", "{input: word}"));
        temp.write_command("flow", &flow_file(FLOW, "bash-flow", "low", &block));
        let bash_dir = temp.root.parent().unwrap().join("bundled-bash");
        std::fs::create_dir_all(&bash_dir).unwrap();
        overcoil_fixtures::executable::write(
            &bash_dir.join("bash"),
            "#!/bin/sh\nprintf done\n",
            0o755,
        )
        .unwrap();
        let fake = super::support::FakeUnapproved::new();
        fake.signing_fails
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut config = temp.config();
        config.bash_dir = Some(bash_dir);
        config.unapproved =
            Some(Arc::clone(&fake) as Arc<dyn overcoil_runtime::unapproved::Platform>);
        let running = start(config).await.unwrap();
        let mut client = Client::connect(&running.protocol_socket()).await;
        client.authenticate(&temp.credential()).await;
        let params = json!({"command": "bash-flow", "inputs": {"word": "hi"}});
        let refused = client
            .call("run.request", params.clone(), Some("bash-flow-1"))
            .await
            .error
            .unwrap();
        assert_eq!(refused.code, "not_approved", "{refused:?}");
        assert!(fake.started().is_empty());

        fake.signing_fails
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let requested = client
            .call("run.request", params, Some("bash-flow-2"))
            .await;
        let result = requested
            .result
            .unwrap_or_else(|| panic!("{:?}", requested.error));
        let run = client
            .wait_for_run(result["run_id"].as_str().unwrap())
            .await;
        assert_eq!(run["state"], "succeeded", "{run:?}");
        assert_eq!(run["admission"], Value::Null);
        assert_eq!(fake.started().len(), 1);
        running.stop().await;
    }

    /// A child the base command's way, printing its word, that reads the saved secret `token`,
    /// so it needs approval of its own once the person asked for that.
    fn reading_a_secret(suffix: &str, name: &str) -> Vec<u8> {
        String::from_utf8(printing(suffix, name, "%s"))
            .unwrap()
            .replace("cwd: /tmp\n", "cwd: /tmp\nenv:\n  TOKEN: {secret: token}\n")
            .into_bytes()
    }

    /// The flow's approval as the app sends it after reading the forecast: every grant the
    /// forecast derived, each child's pin at the generation it holds or the one the tap gives it,
    /// and the children the forecast lists, approved with the flow.
    fn approval_of(flow: &[u8], forecast: &Value, pins: Value) -> Value {
        let mut approve = decision(flow, "allow_scoped", json!({"kind": "any_valid"}));
        approve["children"] = pins;
        approve["step_grants"] = Value::Array(
            forecast["flow"]["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|step| step["grant"].clone())
                .collect(),
        );
        approve["approve_children"] = Value::Array(
            forecast["flow"]["approve_children"]
                .as_array()
                .unwrap()
                .iter()
                .map(|child| {
                    json!({
                        "command_id": child["command_id"],
                        "executable_digest": child["executable_digest"],
                        "schema_digest": child["schema_digest"],
                    })
                })
                .collect(),
        );
        approve
    }

    /// `spec/policy/flows.md`, children approved with the flow: a flow of four steps, one of whose
    /// children needs no approval and has none, is approved with one assertion that covers that
    /// child's admission before the flow's. The forecast lists the child and derives its step's
    /// grant from its run setting; leaving it out of the decision, or naming it at a file that
    /// changed since, is refused and appends nothing; and once approved, the child's admission is
    /// its own, at generation 1, the flow pins it, and the flow runs with no run started without
    /// approval.
    #[tokio::test]
    async fn a_child_that_needs_no_approval_is_approved_with_its_flow_in_one_tap() {
        let (temp, say, greet) = world();
        let tidy = printing("0004", "tidy", "%s");
        temp.write_command("tidy", &tidy);
        {
            let mut store = temp.open_store();
            temp.admit(
                &mut store,
                "tidy.md",
                &tidy,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            );
        }
        let prune = printing("0003", "prune", "%s");
        temp.write_command("prune", &prune);
        let block = format!(
            "steps:\n{}{}{}{}result: [tidy]\n",
            step("caches", "0001", "{input: word}"),
            step("greet", "0002", "hi"),
            step("prune", "0003", "{input: word}"),
            step("tidy", "0004", "{input: word}"),
        );
        let flow = temp.write_command("flow", &flow_file(FLOW, "morning-cleanup", "low", &block));
        let (running, watcher, fake) = starting_unapproved(&temp).await;
        let mut app = app(&running).await;

        let asked = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = Value::Object(
            app.call("admission.forecast", asked.clone(), None)
                .await
                .result
                .unwrap(),
        );
        let (prune_digest, prune_schema) = digests(&prune);
        assert_eq!(
            forecast["flow"]["approve_children"],
            json!([{"command_id": child_id("0003"), "executable_digest": prune_digest,
                    "schema_digest": prune_schema, "generation": 1, "examples": null}])
        );
        assert_eq!(
            forecast["flow"]["steps"][2]["grant"],
            grant("prune", "0003", "allow_scoped", mixed(json!({}), &["word"]))
        );
        let pins = json!([pin(&say, 1), pin(&greet, 1), pin(&prune, 1), pin(&tidy, 1)]);
        let approve = approval_of(&flow, &forecast, pins.clone());

        // Leaving the child out approves none of it, so its pin names a generation it doesn't
        // have.
        let mut without = approve.clone();
        without.as_object_mut().unwrap().remove("approve_children");
        let refusal = refused(&mut app, &temp, &without).await;
        assert_eq!(
            (refusal.code.as_str(), refusal.field.as_deref()),
            ("revision_conflict", Some("/params/decision/children/2"))
        );

        // The challenge's fingerprint covers the child's admission, then the flow's.
        let issued = app
            .call("decision.challenge", json!({"decision": approve}), None)
            .await;
        assert!(issued.ok, "{:?}", issued.error);
        let issued = issued.result.unwrap();
        let child_payload = &issued["child_admissions"][0]["payload"];
        assert_eq!(child_payload["command_id"], child_id("0003"));
        assert_eq!(child_payload["generation"], 1);
        let covered: Vec<Payload> = vec![
            serde_json::from_value(child_payload.clone()).unwrap(),
            serde_json::from_value(issued["payload"].clone()).unwrap(),
        ];
        assert_eq!(
            issued["challenge"]["decision_fingerprint"],
            presence::decisions_fingerprint(&covered)
        );

        // The child's file changes after the person saw it: the assertion obtained for it
        // approves nothing.
        let changed = edit(
            &temp,
            &watcher,
            &mut app,
            "prune",
            &printing("0003", "prune", "pruned %s"),
        )
        .await;
        let before = appended_and_consumed(&temp);
        let answered = app
            .call(
                "decision.admit",
                json!({"decision": approve, "presence": answering(&issued["challenge"])}),
                None,
            )
            .await
            .error
            .unwrap();
        assert_eq!(
            (answered.code.as_str(), answered.field.as_deref()),
            (
                "revision_conflict",
                Some("/params/decision/approve_children/0/executable_digest")
            )
        );
        assert_eq!(appended_and_consumed(&temp), before, "nothing is appended");

        // Read again, the child is approved with the flow at the file it has now.
        let forecast = Value::Object(
            app.call("admission.forecast", asked, None)
                .await
                .result
                .unwrap(),
        );
        let pins = json!([
            pin(&say, 1),
            pin(&greet, 1),
            pin(&changed, 1),
            pin(&tidy, 1)
        ]);
        let approve = approval_of(&flow, &forecast, pins.clone());
        let admitted = admit(&mut app, &approve).await;
        assert_eq!(admitted["generation"], 1);
        assert_eq!(admitted["appended"][0]["command_id"], child_id("0003"));
        assert_eq!(admitted["appended"][0]["generation"], 1);
        let child = admission_of(&temp, &child_id("0003"));
        assert_eq!(child.executable_digest, digests(&changed).0);
        assert_eq!(child.policy, Policy::AllowScoped);
        assert_eq!(child.scope, Some(Scope::AnyValid));
        assert!(child.profiles.is_empty() && child.secret_grants.is_empty());
        assert_eq!(
            serde_json::to_value(&admission_of(&temp, FLOW).flow.unwrap().children).unwrap(),
            pins
        );

        let ran = run_flow(&temp, &running, FLOW, "m-1").await;
        assert_eq!(ran["state"], "succeeded", "{ran}");
        assert!(
            fake.started().is_empty(),
            "every step ran under its own admission"
        );
        running.stop().await;
    }

    /// `spec/policy/flows.md`, children approved with the flow: a low-risk child that reads a saved
    /// secret and names a shipped profile needs no approval, so it has no page of its own and the
    /// flow's tap approves it with what its file names; the preset is stored in the same commit.
    #[tokio::test]
    async fn a_child_approved_with_its_flow_keeps_what_its_file_names() {
        let (temp, say, _) = world();
        let fetch = String::from_utf8(reading_a_secret("0005", "fetch"))
            .unwrap()
            .replace("cwd: /tmp\n", "cwd: /tmp\nprofiles:\n  - claude-code\n")
            .into_bytes();
        temp.write_command("fetch", &fetch);
        let block = format!(
            "steps:\n{}{}result: [fetch]\n",
            step("caches", "0001", "{input: word}"),
            step("fetch", "0005", "{input: word}"),
        );
        let flow = String::from_utf8(flow_file(FLOW, "with-secret", "high", &block))
            .unwrap()
            .replace("risk: high\n", "risk: high\nrun: automatic\n");
        let flow = temp.write_command("flow", flow.as_bytes());
        let (running, _watcher, _fake) = starting_unapproved(&temp).await;
        let mut app = app(&running).await;
        let asked = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = app.call("admission.forecast", asked, None).await;
        let forecast = Value::Object(forecast.result.unwrap());
        let pins = json!([pin(&say, 1), pin(&fetch, 1)]);
        admit(&mut app, &approval_of(&flow, &forecast, pins)).await;
        let child = admission_of(&temp, &child_id("0005"));
        assert_eq!(child.secret_grants.len(), 1);
        assert_eq!(child.secret_grants[0].slot, "token");
        assert_eq!(child.profiles.len(), 1);
        assert_eq!(
            (child.profiles[0].name.as_str(), child.profiles[0].revision),
            ("claude-code", 1)
        );
        let stored = temp.open_store().profiles().unwrap();
        assert!(stored.iter().any(|row| row.name == "claude-code"));
        running.stop().await;
    }

    /// `spec/policy/flows.md`, children approved with the flow: a low-risk sub-flow is approved with
    /// the flow above it, with the low-risk command below it, once the high-risk command below it
    /// is approved on its own page. Until then nothing is offered and naming the sub-flow is
    /// refused; leaving out what the sub-flow needs is refused too; and each of the three gets its
    /// own admission, the sub-flow's holding the pins and grants its own page would derive. A
    /// sub-flow a stricter setting covers is never approved with its parent.
    #[tokio::test]
    async fn a_low_risk_sub_flow_is_approved_with_its_flow_and_what_it_runs() {
        let (temp, _, _) = world();
        let prune = reading_a_secret("0003", "prune");
        temp.write_command("prune", &prune);
        let release = String::from_utf8(printing("0004", "release", "%s"))
            .unwrap()
            .replace("risk: low\n", "risk: high\nrun: automatic\n");
        let release = temp.write_command("release", release.as_bytes());
        let inner = flow_file(
            FLOW,
            "inner",
            "low",
            &format!(
                "steps:\n{}{}result: [prune]\n",
                step("prune", "0003", "{input: word}"),
                step("release", "0004", "hi"),
            ),
        );
        let inner = temp.write_command("inner", &inner);
        let outer = flow_file(
            PARENT,
            "outer",
            "low",
            &format!(
                "steps:\n  - id: nested\n    flow: {{id: \"{FLOW}\"}}\n    inputs: {{word: {{input: word}}}}\n"
            ),
        );
        let outer = super::support::file_schedules::with_schedule(
            &outer,
            &json!([{"timing": {"kind": "daily", "times": ["09:00"], "time_zone": "UTC"}}]),
        );
        let outer = temp.write_command("outer", &outer);
        {
            use crate::approval_settings::helpers::{global, record};
            record(
                &mut temp.open_store(),
                overcoil_runtime::unapproved::NEEDED_WHEN_SCHEDULE,
                global(),
                json!(true),
                None,
            );
        }
        let (running, watcher, fake) = starting_unapproved(&temp).await;
        let mut app = app(&running).await;
        let asked = decision(&outer, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = async |app: &mut Client, asked: &Value| {
            let answer = app.call("admission.forecast", asked.clone(), None).await;
            Value::Object(
                answer
                    .result
                    .unwrap_or_else(|| panic!("{:?}", answer.error)),
            )
        };
        let entry = |bytes: &[u8]| {
            json!({"command_id": pin(bytes, 1)["command_id"], "executable_digest": digests(bytes).0,
                "schema_digest": digests(bytes).1})
        };

        // The high-risk command has no approval yet.
        let early = forecast(&mut app, &asked).await;
        assert_eq!(early["flow"]["approve_children"], json!([]));
        assert!(early["flow"]["steps"][0]["grant"].is_null());
        let nested = json!({"step": "nested", "command_id": FLOW, "policy": "allow_scoped",
            "target": null, "scope": mixed(json!({}), &["word"])});
        let mut approve = asked.clone();
        approve["children"] = json!([pin(&inner, 1)]);
        approve["step_grants"] = json!([nested]);
        approve["approve_children"] = json!([entry(&inner)]);
        let refusal = refused(&mut app, &temp, &approve).await;
        assert_eq!(
            (refusal.code.as_str(), refusal.field.as_deref()),
            ("not_approved", Some("/params/decision/approve_children/0"))
        );

        admit(
            &mut app,
            &decision(&release, "allow_scoped", json!({"kind": "any_valid"})),
        )
        .await;
        let read = forecast(&mut app, &asked).await;
        let listed: Vec<&Value> = read["flow"]["approve_children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|child| &child["command_id"])
            .collect();
        let mut expected = [json!(child_id("0003")), json!(FLOW)];
        expected.sort_by_key(|id| id.to_string());
        assert_eq!(listed, expected.iter().collect::<Vec<_>>());
        assert_eq!(read["flow"]["steps"][0]["grant"], nested);
        assert_eq!(read["flow"]["verdict"]["unattended"]["eligible"], true);

        let refusal = refused(&mut app, &temp, &approve).await;
        assert_eq!(
            (refusal.code.as_str(), refusal.field.as_deref()),
            ("invalid_params", Some("/params/decision/approve_children"))
        );

        let approve = approval_of(&outer, &read, json!([pin(&inner, 1)]));
        let admitted = admit(&mut app, &approve).await;
        assert_eq!(admitted["appended"].as_array().unwrap().len(), 2);
        let sub_flow = admission_of(&temp, FLOW).flow.unwrap();
        assert_eq!(
            serde_json::to_value(&sub_flow.children).unwrap(),
            json!([pin(&prune, 1), pin(&release, 1)])
        );
        assert_eq!(sub_flow.step_grants.len(), 2);
        assert!(sub_flow.unattended.eligible);
        assert_eq!(
            admission_of(&temp, &child_id("0003")).secret_grants.len(),
            1
        );

        // After a later edit of the command below, one tap covers both flows and it again.
        let edited = edit(
            &temp,
            &watcher,
            &mut app,
            "prune",
            &printing("0003", "prune", "pruned %s"),
        )
        .await;
        let again = forecast(&mut app, &asked).await;
        assert_eq!(
            again["flow"]["approve_children"].as_array().unwrap().len(),
            2
        );
        let approve = approval_of(&outer, &again, json!([pin(&inner, 2)]));
        admit(&mut app, &approve).await;
        let sub_flow = admission_of(&temp, FLOW);
        assert_eq!(sub_flow.generation, 2);
        assert_eq!(
            serde_json::to_value(&sub_flow.flow.unwrap().children).unwrap(),
            json!([pin(&edited, 2), pin(&release, 1)])
        );
        let ran = run_flow(&temp, &running, PARENT, "p-1").await;
        assert_eq!(ran["state"], "succeeded", "{ran}");
        assert!(
            fake.started().is_empty(),
            "every step ran under an approval"
        );

        // With a schedule of its own, the setting covers the sub-flow, which gets its own page.
        let scheduled = super::support::file_schedules::with_schedule(
            &inner,
            &json!([{"timing": {"kind": "daily", "times": ["08:00"], "time_zone": "UTC"}}]),
        );
        edit(&temp, &watcher, &mut app, "inner", &scheduled).await;
        let covered = forecast(&mut app, &asked).await;
        assert_eq!(covered["flow"]["approve_children"], json!([]));
        running.stop().await;
    }

    /// `spec/policy/flows.md`, children approved with the flow: what a flow's page says of the
    /// commands inside a sub-flow, two levels down, is read through each flow's `command.graph`,
    /// each command's `command.show` and the forecast. The high-risk command with no approval is
    /// the one that needs it; approved, the forecast lists everything else, and each command
    /// names what it uses. Once a command changes, the graph of the sub-flow that runs it says
    /// it is no longer as pinned, the high-risk flow at the top stays approved, and the file its
    /// approval covered can still be read.
    #[tokio::test]
    async fn the_commands_inside_a_sub_flow_are_read_at_any_depth() {
        let (temp, _, _) = world();
        let prune = reading_a_secret("0003", "prune");
        temp.write_command("prune", &prune);
        let release = String::from_utf8(printing("0004", "release", "%s"))
            .unwrap()
            .replace("risk: low\n", "risk: high\nrun: automatic\n");
        let release = temp.write_command("release", release.as_bytes());
        let deep_id = child_id("0006");
        let deep = flow_file(
            &deep_id,
            "deep",
            "low",
            &format!(
                "steps:\n{}{}result: [prune]\n",
                step("prune", "0003", "{input: word}"),
                step("release", "0004", "hi"),
            ),
        );
        temp.write_command("deep", &deep);
        let calling = |step: &str, id: &str| {
            format!(
                "steps:\n  - id: {step}\n    flow: {{id: \"{id}\"}}\n    inputs: {{word: {{input: word}}}}\n"
            )
        };
        let middle = flow_file(FLOW, "middle", "low", &calling("deep", &deep_id));
        temp.write_command("middle", &middle);
        let outer = String::from_utf8(flow_file(PARENT, "outer", "high", &calling("middle", FLOW)))
            .unwrap()
            .replace("risk: high\n", "risk: high\nrun: automatic\n");
        let outer = temp.write_command("outer", outer.as_bytes());
        let (running, watcher, _fake) = starting_unapproved(&temp).await;
        let mut app = app(&running).await;
        let read = async |app: &mut Client, operation: &str, params: Value| {
            let answer = app.call(operation, params, None).await;
            Value::Object(
                answer
                    .result
                    .unwrap_or_else(|| panic!("{operation}: {:?}", answer.error)),
            )
        };
        let asked = decision(&outer, "allow_scoped", json!({"kind": "any_valid"}));
        let listed = |forecast: &Value| -> Vec<String> {
            forecast["flow"]["approve_children"]
                .as_array()
                .unwrap()
                .iter()
                .map(|child| child["command_id"].as_str().unwrap().to_owned())
                .collect()
        };

        let early = read(&mut app, "admission.forecast", asked.clone()).await;
        assert_eq!(listed(&early), Vec::<String>::new());
        for (flow, child) in [
            (PARENT.to_owned(), FLOW.to_owned()),
            (FLOW.to_owned(), deep_id.clone()),
            (deep_id.clone(), child_id("0003")),
        ] {
            let graph = read(&mut app, "command.graph", json!({"command": flow})).await;
            assert_eq!(graph["steps"][0]["child"], child, "{flow}");
        }
        for (id, needs) in [
            (FLOW.to_owned(), false),
            (deep_id.clone(), false),
            (child_id("0003"), false),
            (child_id("0004"), true),
        ] {
            let shown = read(&mut app, "command.show", json!({"command": id})).await;
            assert_eq!(shown["needs_approval"], needs, "{id}");
        }

        admit(
            &mut app,
            &decision(&release, "allow_scoped", json!({"kind": "any_valid"})),
        )
        .await;
        let forecast = read(&mut app, "admission.forecast", asked.clone()).await;
        let mut inside = vec![child_id("0003"), deep_id.clone(), FLOW.to_owned()];
        inside.sort();
        assert_eq!(listed(&forecast), inside);
        let shown = read(
            &mut app,
            "command.show",
            json!({"command": child_id("0003")}),
        )
        .await;
        assert_eq!(
            shown["eligibility"]["access"],
            json!({"full_disk_access": false, "profiles": [], "secrets": ["token"]})
        );
        admit(
            &mut app,
            &approval_of(&outer, &forecast, json!([pin(&middle, 1)])),
        )
        .await;

        edit(
            &temp,
            &watcher,
            &mut app,
            "prune",
            &printing("0003", "prune", "pruned %s"),
        )
        .await;
        let again = read(&mut app, "admission.forecast", asked.clone()).await;
        assert_eq!(listed(&again), inside);
        // The low-risk sub-flows leave their approval behind; the high-risk flow above them keeps
        // its own, since what changed needs none.
        for (flow, state) in [
            (deep_id.as_str(), "needs_review"),
            (FLOW, "needs_review"),
            (PARENT, "approved"),
        ] {
            let shown = read(&mut app, "command.show", json!({"command": flow})).await;
            assert_eq!(shown["review_state"], state, "{flow}");
        }
        for (flow, holds) in [
            (deep_id.as_str(), vec![false, true]),
            (FLOW, vec![false]),
            (PARENT, vec![false]),
        ] {
            let graph = read(&mut app, "command.graph", json!({"command": flow})).await;
            let pins: Vec<bool> = graph["children"]
                .as_array()
                .unwrap()
                .iter()
                .map(|child| child["pin"]["holds"].as_bool().unwrap())
                .collect();
            assert_eq!(pins, holds, "{flow}");
        }
        let shown = read(
            &mut app,
            "command.show",
            json!({"command": child_id("0003")}),
        )
        .await;
        let covered = overcoil_format::full_file_revision(&prune);
        assert_eq!(shown["approval"]["full_file_revision"], covered);
        let before = read(
            &mut app,
            "command.source",
            json!({"command": child_id("0003"), "revision": covered}),
        )
        .await;
        assert_eq!(before["content"].as_str().unwrap().as_bytes(), prune);
        // The sub-flows' own files didn't change.
        for (id, file) in [(deep_id.as_str(), &deep), (FLOW, &middle)] {
            let shown = read(&mut app, "command.show", json!({"command": id})).await;
            assert_eq!(
                shown["approval"]["full_file_revision"],
                overcoil_format::full_file_revision(file)
            );
        }
        running.stop().await;
    }

    /// `spec/policy/flows.md`, children approved with the flow: a child that reads a saved secret
    /// needs approval of its own, so the forecast lists no child and derives no grant for its
    /// step, and a decision naming it is refused at its entry, appending nothing, neither the
    /// child's admission nor the flow's.
    #[tokio::test]
    async fn a_child_that_needs_its_own_approval_is_never_approved_with_its_flow() {
        let (temp, say, _) = world();
        let fetch = reading_a_secret("0005", "fetch");
        temp.write_command("fetch", &fetch);
        let block = format!(
            "steps:\n{}{}result: [fetch]\n",
            step("caches", "0001", "{input: word}"),
            step("fetch", "0005", "{input: word}"),
        );
        let flow = temp.write_command("flow", &flow_file(FLOW, "with-secret", "low", &block));
        crate::without_approval::helpers::ask_for_access(&mut temp.open_store());
        let (running, _watcher, _fake) = starting_unapproved(&temp).await;
        let mut app = app(&running).await;

        let asked = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = Value::Object(
            app.call("admission.forecast", asked, None)
                .await
                .result
                .unwrap(),
        );
        assert_eq!(forecast["flow"]["approve_children"], json!([]));
        assert!(forecast["flow"]["steps"][1]["grant"].is_null());

        let (executable_digest, schema_digest) = digests(&fetch);
        let mut approve = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        approve["children"] = json!([pin(&say, 1), pin(&fetch, 1)]);
        approve["step_grants"] = json!([
            forecast["flow"]["steps"][0]["grant"],
            grant("fetch", "0005", "allow_scoped", mixed(json!({}), &["word"]))
        ]);
        approve["approve_children"] = json!([{"command_id": child_id("0005"),
            "executable_digest": executable_digest, "schema_digest": schema_digest}]);
        let refusal = refused(&mut app, &temp, &approve).await;
        assert_eq!(
            (
                refusal.code.as_str(),
                refusal.field.as_deref(),
                &refusal.details["reason"]
            ),
            (
                "not_approved",
                Some("/params/decision/approve_children/0"),
                &json!("never_approved")
            )
        );
        let store = temp.open_store();
        assert!(
            store.records().unwrap().iter().all(|record| !matches!(
                &record.payload,
                Payload::Admission(admission)
                    if admission.command_id == FLOW || admission.command_id == child_id("0005")
            )),
            "neither the child nor the flow is approved"
        );
        running.stop().await;
    }

    /// The morning clean-up of four steps on a button, whose child `prune` needs no approval,
    /// approved with it in one tap: the flow's file, the children's files, and the runtime with its watcher.
    async fn cleanup_approved_with_prune() -> (
        Temp,
        Running,
        Arc<FakeWatcher>,
        Arc<super::support::FakeUnapproved>,
        Client,
        [Vec<u8>; 4],
        Vec<u8>,
    ) {
        let (temp, say, greet) = world();
        let tidy = printing("0004", "tidy", "%s");
        temp.write_command("tidy", &tidy);
        {
            let mut store = temp.open_store();
            temp.admit(
                &mut store,
                "tidy.md",
                &tidy,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            );
        }
        let prune = printing("0003", "prune", "%s");
        temp.write_command("prune", &prune);
        let block = format!(
            "steps:\n{}{}{}{}result: [tidy]\n",
            step("caches", "0001", "{input: word}"),
            step("greet", "0002", "hi"),
            step("prune", "0003", "{input: word}"),
            step("tidy", "0004", "{input: word}"),
        );
        // On a Raycast button, which the person asked approval for, so the flow needs its own.
        let flow = String::from_utf8(flow_file(FLOW, "morning-cleanup", "low", &block))
            .unwrap()
            .replace(
                "timeout_seconds: 60\n",
                "timeout_seconds: 60\nbuttons: [raycast]\n",
            );
        let flow = temp.write_command("flow", flow.as_bytes());
        crate::without_approval::helpers::ask_for_access(&mut temp.open_store());
        let (running, watcher, fake) = starting_unapproved(&temp).await;
        let mut app = app(&running).await;
        let asked = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = Value::Object(
            app.call("admission.forecast", asked, None)
                .await
                .result
                .unwrap(),
        );
        let pins = json!([pin(&say, 1), pin(&greet, 1), pin(&prune, 1), pin(&tidy, 1)]);
        admit(&mut app, &approval_of(&flow, &forecast, pins)).await;
        (
            temp,
            running,
            watcher,
            fake,
            app,
            [say, greet, prune, tidy],
            flow,
        )
    }

    /// A command's review state and `needs_approval` as `command.show` reports them.
    async fn shown(app: &mut Client, name: &str) -> (Value, Value) {
        let shown = app
            .call(
                "command.show",
                json!({"command": format!("fixtures/{name}.md")}),
                None,
            )
            .await
            .result
            .unwrap();
        (
            shown["review_state"].clone(),
            shown["needs_approval"].clone(),
        )
    }

    /// `spec/policy/flows.md`, child revisions: a child approved with its flow whose file then
    /// changes and that still needs no approval leaves the flow approved: `command.show` and
    /// `command.list` say so, and its runs go on, the changed child's step without approval. The
    /// forecast lists the changed child at its next generation, and approving the flow again
    /// approves it with the flow in the same tap, at generation 2, pinned by the flow's generation
    /// 2, after which no step run is started without approval.
    #[tokio::test]
    async fn a_changed_child_approved_with_its_flow_is_approved_with_it_again() {
        let (temp, running, watcher, fake, mut app, [say, greet, _, tidy], flow) =
            cleanup_approved_with_prune().await;
        assert_eq!(shown(&mut app, "flow").await.0, "approved");

        let changed = edit(
            &temp,
            &watcher,
            &mut app,
            "prune",
            &printing("0003", "prune", "pruned %s"),
        )
        .await;
        let (state, needs_approval) = shown(&mut app, "flow").await;
        assert_eq!(state, "approved", "the flow doesn't wait for the person");
        assert_eq!(needs_approval, true, "it is one that needs approval");
        // The child still needs no approval, so it has no page of its own.
        assert_eq!(
            shown(&mut app, "prune").await,
            (json!("needs_review"), json!(false))
        );
        let listed = app
            .call(
                "command.list",
                json!({"review_states": ["needs_review"]}),
                None,
            )
            .await
            .result
            .unwrap();
        let ids: Vec<&str> = listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        assert!(!ids.contains(&FLOW), "{listed:?}");
        let ran = run_flow(&temp, &running, FLOW, "m-edited").await;
        assert_eq!(ran["state"], "succeeded", "{ran}");
        assert_eq!(ran["admission"]["generation"], 1, "{ran}");
        assert_eq!(
            fake.started().len(),
            1,
            "only the changed child's step ran without approval"
        );

        let asked = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = Value::Object(
            app.call("admission.forecast", asked, None)
                .await
                .result
                .unwrap(),
        );
        let (executable_digest, schema_digest) = digests(&changed);
        assert_eq!(
            forecast["flow"]["approve_children"],
            json!([{"command_id": child_id("0003"), "executable_digest": executable_digest,
                    "schema_digest": schema_digest, "generation": 2, "examples": null}])
        );
        let pins = json!([
            pin(&say, 1),
            pin(&greet, 1),
            pin(&changed, 2),
            pin(&tidy, 1)
        ]);
        let admitted = admit(&mut app, &approval_of(&flow, &forecast, pins.clone())).await;
        assert_eq!(admitted["generation"], 2);
        assert_eq!(admitted["appended"][0]["command_id"], child_id("0003"));
        assert_eq!(admitted["appended"][0]["generation"], 2);
        let child = admission_of(&temp, &child_id("0003"));
        assert_eq!(
            (child.generation, child.executable_digest.as_str()),
            (2, executable_digest.as_str())
        );
        let pinned = admission_of(&temp, FLOW);
        assert_eq!(pinned.generation, 2);
        assert_eq!(
            serde_json::to_value(&pinned.flow.unwrap().children).unwrap(),
            pins
        );
        assert_eq!(shown(&mut app, "flow").await.0, "approved");
        assert_eq!(shown(&mut app, "prune").await.0, "approved");

        let ran = run_flow(&temp, &running, FLOW, "m-2").await;
        assert_eq!(ran["state"], "succeeded", "{ran}");
        assert_eq!(
            fake.started().len(),
            1,
            "every step ran under its own admission"
        );
        running.stop().await;
    }

    /// `spec/policy/decisions.md`, approving a flow, rule 2, and `decision.admit`'s schedules: a
    /// flow approved with a child that needs no approval, whose next version adds a schedule
    /// while that child's file changed too. The one tap approves the changed child with the flow
    /// again, and the schedule's requirements read the child as if its admission were appended,
    /// so the flow's unattended verdict holds and the schedule is turned on; the challenge
    /// checks the same, before the Touch ID.
    #[tokio::test]
    async fn a_schedule_added_with_a_changed_child_approved_with_its_flow_is_turned_on() {
        let (temp, running, watcher, _fake, mut app, [say, greet, _, tidy], flow) =
            cleanup_approved_with_prune().await;
        let changed = edit(
            &temp,
            &watcher,
            &mut app,
            "prune",
            &printing("0003", "prune", "pruned %s"),
        )
        .await;
        let scheduled = String::from_utf8(flow)
            .unwrap()
            .replace(
                "buttons: [raycast]\n",
                "buttons: [raycast]\nschedule:\n  - timing: {kind: weekly, days: [monday], \
                 times: [\"07:00\"], time_zone: Europe/Belgrade}\n    inputs: {word: hi}\n    \
                 missed: {policy: run_latest, max_lateness_seconds: 43200}\n",
            )
            .into_bytes();
        let flow = edit(&temp, &watcher, &mut app, "flow", &scheduled).await;
        assert_eq!(shown(&mut app, "flow").await.0, "needs_review");

        let asked = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = Value::Object(
            app.call("admission.forecast", asked, None)
                .await
                .result
                .unwrap(),
        );
        assert_eq!(
            forecast["flow"]["approve_children"][0]["command_id"],
            child_id("0003")
        );
        assert_eq!(forecast["flow"]["verdict"]["unattended"]["eligible"], true);
        let pins = json!([
            pin(&say, 1),
            pin(&greet, 1),
            pin(&changed, 2),
            pin(&tidy, 1)
        ]);
        let admitted = admit(&mut app, &approval_of(&flow, &forecast, pins)).await;
        assert_eq!(admitted["generation"], 2);
        assert_eq!(admitted["appended"][0]["command_id"], child_id("0003"));
        assert_eq!(shown(&mut app, "flow").await.0, "approved");
        assert_eq!(shown(&mut app, "prune").await.0, "approved");
        let listed = app
            .call("schedule.list", json!({"command": FLOW}), None)
            .await
            .result
            .unwrap();
        let items = listed["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "{listed:?}");
        assert_eq!(items[0]["state"], "enabled", "{listed:?}");
        running.stop().await;
    }

    /// `spec/policy/flows.md`, child revisions: a child approved with its flow whose file now
    /// reads a secret needs approval of its own. The flow is back to review all the same, but the
    /// forecast lists no child to approve with it and derives no grant for that step, so the flow
    /// waits for the child's own page, which the child now has.
    #[tokio::test]
    async fn a_changed_child_that_now_needs_its_own_approval_blocks_its_flow() {
        let (temp, running, watcher, _fake, mut app, _, flow) = cleanup_approved_with_prune().await;
        edit(
            &temp,
            &watcher,
            &mut app,
            "prune",
            &reading_a_secret("0003", "prune"),
        )
        .await;
        assert_eq!(shown(&mut app, "flow").await.0, "needs_review");
        assert_eq!(
            shown(&mut app, "prune").await,
            (json!("needs_review"), json!(true)),
            "the child has its own page"
        );
        let asked = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = Value::Object(
            app.call("admission.forecast", asked, None)
                .await
                .result
                .unwrap(),
        );
        assert_eq!(forecast["flow"]["approve_children"], json!([]));
        assert!(forecast["flow"]["steps"][2]["grant"].is_null());
        running.stop().await;
    }

    /// Stores a verification of `bytes`, the file of `command_id`, against its examples revision
    /// that ended `failed`.
    fn failed_verification(temp: &Temp, command_id: &str, bytes: &[u8], examples_revision: &Value) {
        let record = json!({
            "overcoil_verification": 1, "verification_id": "ver_child_examples",
            "command_id": command_id,
            "full_file_revision": overcoil_format::full_file_revision(bytes),
            "executable_digest": digests(bytes).0,
            "examples_revision": examples_revision,
            "started_at": overcoil_store::instant::to_time(super::support::NOW_MS),
            "completed_at": overcoil_store::instant::to_time(super::support::NOW_MS + 1),
            "state": "failed", "cases": []
        });
        let record: overcoil_runtime::verification::VerificationRecord =
            serde_json::from_value(record).unwrap();
        let db = temp.db();
        db.execute(
            "INSERT INTO verifications (verification_id, command_id, principal_id, request_id,
                state, started_at, completed_at, full_file_revision, executable_digest,
                examples_revision, record_json)
             VALUES (?1, ?2, ?3, 'verify-child', 'failed', ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                record.verification_id,
                command_id,
                temp.credential().principal_id,
                super::support::NOW_MS,
                super::support::NOW_MS + 1,
                record.full_file_revision,
                record.executable_digest,
                record.examples_revision,
                serde_json::to_string(&record).unwrap(),
            ],
        )
        .unwrap();
    }

    /// `spec/policy/decisions.md`, `admission.forecast`: each child the flow's tap would approve
    /// with it carries its saved examples' status on its current file, so the page can say a
    /// child's examples failed before the person presses Approve. Unverified examples are listed
    /// as such; once a verification of the child's file failed, the forecast says `failed`, and a
    /// decision naming the child is refused with `examples_failing` at its entry.
    #[tokio::test]
    async fn the_forecast_says_a_child_approved_with_the_flow_failed_its_examples() {
        let (temp, say, _) = world();
        let prune = printing("0003", "prune", "%s");
        temp.write_command("prune", &prune);
        let case = temp.root.join("prune.examples").join("one");
        std::fs::create_dir_all(&case).unwrap();
        std::fs::write(
            case.join("example.json"),
            br#"{"overcoil_example": 1, "params": {}, "expect": []}"#,
        )
        .unwrap();
        let block = format!(
            "steps:\n{}{}result: [prune]\n",
            step("caches", "0001", "{input: word}"),
            step("prune", "0003", "{input: word}"),
        );
        let flow = temp.write_command("flow", &flow_file(FLOW, "examples", "low", &block));
        let (running, _watcher, _fake) = starting_unapproved(&temp).await;
        let mut app = app(&running).await;
        let asked = decision(&flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = Value::Object(
            app.call("admission.forecast", asked.clone(), None)
                .await
                .result
                .unwrap(),
        );
        assert_eq!(
            forecast["flow"]["approve_children"][0]["examples"],
            "unverified"
        );
        let pins = json!([pin(&say, 1), pin(&prune, 1)]);
        let approve = approval_of(&flow, &forecast, pins.clone());
        let issued = app
            .call("decision.challenge", json!({"decision": approve}), None)
            .await
            .result
            .unwrap();
        let examples_revision =
            issued["child_admissions"][0]["payload"]["examples"]["examples_revision"].clone();
        assert!(examples_revision.is_string(), "{issued:?}");

        failed_verification(&temp, &child_id("0003"), &prune, &examples_revision);
        let forecast = Value::Object(
            app.call("admission.forecast", asked, None)
                .await
                .result
                .unwrap(),
        );
        assert_eq!(
            forecast["flow"]["approve_children"][0]["examples"],
            "failed"
        );
        let error = refused(&mut app, &temp, &approval_of(&flow, &forecast, pins)).await;
        assert_eq!(
            (error.code.as_str(), error.field.as_deref()),
            (
                "examples_failing",
                Some("/params/decision/approve_children/0")
            )
        );
        running.stop().await;
    }
}
