//! `admission.forecast` (`spec/policy/decisions.md`): what a `decision.admit` of a command would
//! derive, a flow's step grants from its children, and which flows it could re-acknowledge,
//! before the person decides. It decides, grants, records and challenges nothing.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_catalogue::Composition;
use overcoil_format::Risk;
use overcoil_protocol::decisions::{
    AdmissionDecision, AdmissionForecastParams, AdmissionForecastResult, ChildApprovalForecast,
    FlowForecast, GrantExcess, GrantForecast, ReacknowledgmentForecast,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::ExamplesStatus;
use overcoil_store::policy::{
    Admission, ChildPin, FlowAdmission, Payload, Policy, StepGrant, UnattendedVerdict,
};

use super::approve::{self, ChildFacts, FlowFacts};
use super::carry::{self, Carries, Listed};
use super::decide::{self, Deciding, Verdict};
use super::facts::World;
use super::rules;
use crate::chain::ChainView;
use crate::decisions::{self, ExamplesSeen};
use crate::error;
use crate::gates;
use crate::ops::parse_params;
use crate::server::Shared;

fn invalid(field: &str, message: &str) -> Box<ProtocolError> {
    error::error("invalid_params", message, Some(field), json!({}))
}

/// A verdict as the record schema's `flow_verdict` holds it.
pub fn verdict_map(verdict: &Verdict) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("effective_risk".to_owned(), json!(verdict.0.as_str()));
    map.insert(
        "unattended".to_owned(),
        serde_json::to_value(&verdict.1).unwrap_or(Value::Null),
    );
    map
}

fn object<T: serde::Serialize>(value: &T) -> Map<String, Value> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// The reason the protocol names for a rule a derived grant fails.
fn excess(rule: gates::Exceeds) -> GrantExcess {
    match rule {
        gates::Exceeds::Policy => GrantExcess::Policy,
        gates::Exceeds::Scope => GrantExcess::Scope,
        gates::Exceeds::Target => GrantExcess::Target,
    }
}

/// The protocol's examples status for the record's.
pub fn examples_status(status: overcoil_store::policy::ExamplesStatus) -> ExamplesStatus {
    match status {
        overcoil_store::policy::ExamplesStatus::Passed => ExamplesStatus::Passed,
        overcoil_store::policy::ExamplesStatus::Failed => ExamplesStatus::Failed,
        overcoil_store::policy::ExamplesStatus::Unverified => ExamplesStatus::Unverified,
    }
}

/// What a flow's approval would derive: each step's forecast, the grants derived for the steps
/// whose child has an approval in force that admits its file, and the verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct Forecasted {
    pub steps: Vec<GrantForecast>,
    /// The admission of each child the decision would approve with the flow, ordered by command
    /// ID.
    pub approved_with: Vec<Admission>,
    pub grants: Vec<StepGrant>,
    pub verdict: Verdict,
}

/// The forecast of a flow's approval from its facts (`spec/policy/decisions.md`,
/// `admission.forecast`), after `decision.admit`'s own rules: no composition error and the flow's
/// own policy against its effective risk, each refusal at the member of the forecast's
/// parameters; then each step's scope, the grant derived from its child and the rule it fails
/// against the child, and the verdict with those grants.
pub fn flow_forecast(
    flow: &FlowFacts,
    children: &BTreeMap<String, ChildFacts>,
    policy: Policy,
    key: &[u8],
) -> Result<Forecasted, Box<ProtocolError>> {
    // Every child the tap would approve with the flow derives its grant as if approved.
    let (children, approved_with) = approve::with_flow_applied(children);
    let children = &children;
    if flow.composition_error {
        return Err(error::simple(
            "command_invalid",
            "The flow doesn\u{2019}t fit the commands it names.",
        ));
    }
    let underivable = || {
        error::simple(
            "command_invalid",
            "The flow binds a value its child\u{2019}s declaration refuses.",
        )
    };
    if !crate::decisions::meets_risk_floor(approve::effective_risk(flow, children), policy) {
        return Err(invalid(
            "/params/policy",
            "The policy is below the floor the flow\u{2019}s effective risk sets.",
        ));
    }
    let mut steps = Vec::new();
    let mut grants = Vec::new();
    for step in flow.steps.iter().filter(|step| step.takes_a_grant()) {
        let child = children.get(&step.child).ok_or_else(underivable)?;
        let scope = rules::derive_scope(&step.child, &child.params, &step.bindings, key)
            .map_err(|_| underivable())?;
        let derived = approve::derived(step, child, key)?;
        steps.push(GrantForecast {
            step: step.id.clone(),
            command_id: step.child.clone(),
            scope: object(&scope),
            grant: derived.as_ref().map(|(grant, _)| object(grant)),
            exceeds: derived.as_ref().and_then(|(_, rule)| rule.map(excess)),
        });
        if let Some((grant, _)) = derived {
            grants.push(grant);
        }
    }
    let verdict = approve::verdict_with(flow, children, &grants);
    Ok(Forecasted {
        steps,
        approved_with,
        grants,
        verdict,
    })
}

/// What the forecast says of one flow it lists: the refusal a decision naming it would answer,
/// none when it could be re-acknowledged, and its verdict before and after.
#[derive(Debug, Clone, PartialEq)]
pub struct Judgment {
    pub refusal: Option<Box<ProtocolError>>,
    pub before: Verdict,
    pub after: Option<Verdict>,
}

impl Carries for Judgment {
    fn carried(&self) -> bool {
        self.refusal.is_none()
    }
}

/// A listed flow as the forecast's result names it.
pub fn entry(listed: Listed<Judgment>) -> ReacknowledgmentForecast {
    let (code, details) = match listed.judgment.refusal {
        Some(refusal) => (Some(refusal.code.clone()), Some(refusal.details.clone())),
        None => (None, None),
    };
    ReacknowledgmentForecast {
        command_id: listed.command_id,
        pins_flows: listed.pins_flows,
        code,
        details,
        before: verdict_map(&listed.judgment.before),
        after: listed.judgment.after.as_ref().map(verdict_map),
    }
}

/// The flows whose approval in force pins each command, in `command.dependents` order: root
/// name, then flow name, then ID. A flow whose file is gone sorts by its ID alone under its
/// root.
fn dependents_index(
    records: &[overcoil_store::chain::ChainRecord],
    composition: &Composition,
) -> BTreeMap<String, Vec<String>> {
    let chain = ChainView::new(records);
    let mut flows: Vec<String> = records
        .iter()
        .filter_map(|record| match &record.payload {
            Payload::Admission(admission) if admission.flow.is_some() => {
                Some(admission.command_id.clone())
            }
            _ => None,
        })
        .collect();
    flows.sort();
    flows.dedup();
    let mut keyed: Vec<((String, String, String), Vec<String>)> = flows
        .into_iter()
        .filter_map(|flow_id| {
            let admission = chain.admission_in_force(&flow_id)?.payload;
            let pins = admission.flow?.children;
            let name = composition
                .resolve(&flow_id)
                .map(|member| member.name().to_owned())
                .unwrap_or_default();
            Some((
                (admission.source.root, name, flow_id),
                pins.into_iter().map(|pin| pin.command_id).collect(),
            ))
        })
        .collect();
    keyed.sort();
    let mut index: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for ((_, _, flow_id), pins) in keyed {
        for pinned in pins {
            index.entry(pinned).or_default().push(flow_id.clone());
        }
    }
    index
}

/// `admission.forecast`: `decision.admit`'s rules on the reference, the digests, the policy,
/// scope and target, and the profiles; for a flow, the forecast of its derived grants and
/// verdict; and the flows the decision's re-acknowledgments could name.
pub(crate) async fn serve(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: AdmissionForecastParams = parse_params(params)?;
    let catalogue = shared.catalogue();
    let composition = Composition::from_catalogue(&catalogue);
    // The examples of every flow the forecast could list, and of the command.
    let mut named: Vec<String> = composition
        .members()
        .iter()
        .filter(|member| member.flow().is_some())
        .map(|member| member.id().to_owned())
        .collect();
    named.push(params.command_id.clone());
    // And of each child a flow's tap could approve with it, whose status the forecast reports.
    if let Some(flow) = composition
        .resolve(&params.command_id)
        .and_then(|member| member.flow())
    {
        named.extend(rules::children_of(&rules::grant_steps(flow)));
    }
    let examples = ExamplesSeen::revisions(shared, named.iter().map(String::as_str)).await;
    let now = shared.now_ms();
    let key = shared.commitment_key();
    let owner = Arc::clone(shared);
    let result = shared
        .with_store(move |store| {
            let records = store.records().map_err(decisions::store_error)?;
            let rows = store.profiles().map_err(decisions::store_error)?;
            let decision = AdmissionDecision {
                command_id: params.command_id.clone(),
                executable_digest: params.executable_digest.clone(),
                schema_digest: params.schema_digest.clone(),
                policy: params.policy,
                scope: params.scope.clone(),
                target: params.target.clone(),
                profiles: params.profiles.clone(),
                secret_grants: params.secret_grants.clone(),
                examples_override: false,
                children: None,
                step_grants: None,
                approve_children: Vec::new(),
                reacknowledge: Vec::new(),
            };
            let built = decisions::build_admission(
                "/params",
                &catalogue,
                &decision,
                &records,
                &rows,
                None,
                decisions::PolicyRule::RunSetting,
            )?;
            let ctx = Deciding {
                shared: &owner,
                store,
                catalogue: &catalogue,
                composition: &composition,
                records: &records,
                rows: &rows,
                examples: &examples,
                key,
                now,
            };
            forecast(&ctx, &params, built.admission, built.flow.as_ref())
        })
        .await
        .map_err(decisions::internal)??;
    decisions::to_map(&result)
}

/// The forecast over what `ctx` reads, once `decision.admit`'s own rules hold for `admission`.
fn forecast(
    ctx: &Deciding<'_>,
    params: &AdmissionForecastParams,
    admission: Admission,
    flow: Option<&overcoil_format::v2::Command>,
) -> Result<AdmissionForecastResult, Box<ProtocolError>> {
    let world = World {
        catalogue: ctx.catalogue,
        composition: ctx.composition,
        records: ctx.records,
        profiles: ctx.rows,
        key: &ctx.key,
    };
    let chain = world.chain();
    // The admission a decision would append that opens the list: the command's own, after the
    // admission of each child a flow's tap would approve with it.
    let mut heads: Vec<(String, Payload)> = Vec::new();
    let mut approved_with: Vec<Admission> = Vec::new();
    let flow_forecast = match flow {
        None => {
            heads.push((
                admission.command_id.clone(),
                Payload::Admission(admission.clone()),
            ));
            None
        }
        Some(flow) => {
            let facts = world.flow_facts(flow);
            let mut children = world.children_facts(&facts, 1);
            decide::offer_with_flow(ctx, &mut children)?;
            let forecasted = flow_forecast(&facts, &children, admission.policy, &ctx.key)?;
            let (children, _) = approve::with_flow_applied(&children);
            approved_with = forecasted.approved_with.clone();
            let pins: Vec<ChildPin> = rules::children_of(&facts.steps)
                .into_iter()
                .filter_map(|id| {
                    let child = children.get(&id)?;
                    Some(ChildPin {
                        command_id: id,
                        executable_digest: child.executable_digest.clone(),
                        generation: child.generation?,
                    })
                })
                .collect();
            heads.push((
                admission.command_id.clone(),
                Payload::Admission(Admission {
                    flow: Some(Box::new(FlowAdmission {
                        children: pins,
                        effective_risk: forecasted.verdict.0,
                        step_grants: forecasted.grants.clone(),
                        unattended: forecasted.verdict.1.clone(),
                    })),
                    ..admission.clone()
                }),
            ));
            Some(forecasted)
        }
    };
    let index = dependents_index(ctx.records, ctx.composition);
    let head_ids: Vec<String> = heads.iter().map(|(id, _)| id.clone()).collect();
    let carried: RefCell<Vec<(usize, Payload)>> = RefCell::new(Vec::new());
    let mut lists = carry::forecast(
        &head_ids,
        flow.map(|flow| flow.frontmatter.id.as_str()),
        |command| index.get(command).cloned().unwrap_or_default(),
        |flow_id| {
            chain
                .admission_in_force(flow_id)
                .and_then(|current| current.payload.flow)
                .map(|flow| {
                    flow.children
                        .into_iter()
                        .map(|pin| pin.command_id)
                        .collect()
                })
                .unwrap_or_default()
        },
        |flow_id, moved, placement| {
            let pending: Vec<Payload> = approved_with
                .iter()
                .map(|admission| Payload::Admission(admission.clone()))
                .chain(
                    heads[..=placement.min(heads.len().saturating_sub(1))]
                        .iter()
                        .map(|(_, payload)| payload.clone()),
                )
                .chain(
                    carried
                        .borrow()
                        .iter()
                        .filter(|(at, _)| *at <= placement)
                        .map(|(_, payload)| payload.clone()),
                )
                .collect();
            let records = decide::extended(ctx.records, &pending, ctx.now);
            let judged = decide::judge(ctx, &records, flow_id, moved);
            let before = judged.before.unwrap_or_else(|| {
                (
                    Risk::Destructive,
                    UnattendedVerdict {
                        eligible: false,
                        reasons: Vec::new(),
                    },
                )
            });
            match judged.outcome {
                Ok(carried_flow) => {
                    let failing = ExamplesSeen::read(
                        ctx.store,
                        flow_id,
                        ctx.examples.get(flow_id).cloned().flatten(),
                    )
                    .and_then(|seen| {
                        decisions::examples_basis(
                            "",
                            ctx.catalogue,
                            &carried_flow.admission.executable_digest,
                            &seen,
                            false,
                            decisions::override_needed(ctx.records, flow_id),
                        )
                    })
                    .err();
                    if failing.is_none() {
                        carried
                            .borrow_mut()
                            .push((placement, Payload::Admission(carried_flow.admission)));
                    }
                    Judgment {
                        refusal: failing,
                        before,
                        after: Some(carried_flow.after),
                    }
                }
                Err((refusal, after)) => Judgment {
                    refusal: Some(refusal),
                    before,
                    after,
                },
            }
        },
    );
    let own = lists.pop().unwrap_or_default();
    let flow_result = flow_forecast.map(|forecasted| FlowForecast {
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
                    .map(|basis| examples_status(basis.status)),
            })
            .collect(),
        verdict: verdict_map(&forecasted.verdict),
    });
    Ok(AdmissionForecastResult {
        command_id: params.command_id.clone(),
        flow: flow_result,
        reacknowledgments: own.into_iter().map(entry).collect(),
    })
}
