//! Approving a flow, and re-acknowledging the flows that pin a command, with a version's tap
//! (`spec/policy/decisions.md`: approving a flow, re-acknowledging flows and
//! `admission.forecast`).
//!
//! The decision is read back through `admission.forecast` on the approval endpoint, which
//! decides nothing: the grant the runtime derives for each step from its child, the verdict,
//! and the flows the decision could re-acknowledge. The decision the core sends carries exactly
//! the grants the forecast derived, each child's pin as `command.show` reports its approval in
//! force, and the flows it re-acknowledges; the runtime checks every rule again.

use std::collections::BTreeSet;

use overcoil_protocol::decisions::{
    AdmissionForecastParams, AdmissionForecastResult, ChildApproval, ChildApprovalForecast,
    FlowForecast, Reacknowledgment,
};
use overcoil_protocol::ops::{CommandGraphResult, ExamplesStatus, ReviewState, RunPolicy};
use serde_json::{Map, Value as Json};

use crate::client::ProtocolClient;

use super::channel::{ApprovalChannel, ChannelError, ChildPin, FlowDecision};
use super::error::ActionError;
use super::flow_review::{self};
use super::flow_run::Shape;
use super::model::ReviewModel;
use super::review;
use super::{AppCore, strings};

/// What `admission.forecast` answered for the review's choices as they stand.
#[derive(Debug, Default)]
pub(crate) enum ForecastRead {
    /// The review has no decision the forecast speaks of.
    #[default]
    NotAsked,
    Read(Box<AdmissionForecastResult>),
    /// The runtime doesn't serve `admission.forecast`.
    Unserved,
    /// The runtime refused it, or the approval endpoint couldn't be reached.
    Refused,
}

impl ForecastRead {
    pub(crate) fn result(&self) -> Option<&AdmissionForecastResult> {
        match self {
            Self::Read(result) => Some(result),
            Self::NotAsked | Self::Unserved | Self::Refused => None,
        }
    }
}

/// The policy a step grant names.
fn policy_of(grant: &Map<String, Json>) -> Option<RunPolicy> {
    serde_json::from_value(grant.get("policy")?.clone()).ok()
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Reads the forecast for the review's decision as it stands, so every grant shown is one
    /// the forecast derived.
    pub(super) fn read_forecast(&mut self) -> Result<(), ActionError> {
        let review = self
            .model
            .review
            .as_ref()
            .ok_or(ActionError::NoReviewOpen)?;
        let Some(params) = forecast_params(review) else {
            self.review_mut()?.forecast = ForecastRead::NotAsked;
            return Ok(());
        };
        let read = match self.channel.forecast(&params) {
            Ok(result) => ForecastRead::Read(Box::new(result)),
            Err(ChannelError::Refused(error)) if error.code == "unknown_operation" => {
                ForecastRead::Unserved
            }
            Err(_) => ForecastRead::Refused,
        };
        self.review_mut()?.forecast = read;
        Ok(())
    }
}

/// The forecast's parameters for the review's decision: the command's approval as the person
/// would decide it now. None when the review has no decision the
/// forecast speaks of: it is neither a flow nor a command waiting for a decision that flows pin.
pub(crate) fn forecast_params(review: &ReviewModel) -> Option<AdmissionForecastParams> {
    let show = &review.show;
    let pinned = review.used_by.is_some_and(|flows| flows > 0)
        && show.core.review_state != Some(ReviewState::Approved);
    if review.flow.is_none() && !pinned {
        return None;
    }
    let object = |value: Json| match value {
        Json::Object(map) => Some(map),
        _ => None,
    };
    let scope = (review.policy == RunPolicy::AllowScoped)
        .then(|| serde_json::to_value(review::chosen_scope(review)).ok())
        .flatten()
        .and_then(object);
    // The profiles the tap would name, as the admission names them; a command whose profiles
    // have no revision to name has no decision to forecast.
    let profiles = super::decision::admission_profiles(review)
        .ok()?
        .into_iter()
        .filter_map(|profile| serde_json::to_value(profile).ok().and_then(object))
        .collect();
    let secret_grants = review::chosen_grants(review)
        .into_iter()
        .filter_map(|grant| serde_json::to_value(grant).ok().and_then(object))
        .collect();
    Some(AdmissionForecastParams {
        command_id: show.core.id.clone()?,
        executable_digest: show.core.executable_digest.clone()?,
        schema_digest: show.core.schema_digest.clone()?,
        policy: review.policy,
        scope,
        target: None,
        profiles,
        secret_grants,
    })
}

/// The forecast of a flow, when one was read.
fn flow_forecast(review: &ReviewModel) -> Option<&FlowForecast> {
    review.forecast.result()?.flow.as_ref()
}

/// One dynamic edge of a step grant that runs on its own: an input its step binds to a value
/// decided at run time, which the person accepts by approving the flow (`spec/policy/flows.md`,
/// step grants).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edge {
    /// `archive.files ← scan /files`.
    pub text: String,
    /// Whether an agent's output decides it, as `command.graph` says.
    pub agent: bool,
}

/// Every dynamic edge of the step grants the forecast derived that run on its own, in the
/// forecast's order of steps and each scope's order of its `any_valid` members. The grants are
/// the ones the decision carries, so the page lists exactly the `any_valid` members the person's
/// one Touch ID covers.
pub(crate) fn edges(review: &ReviewModel) -> Vec<Edge> {
    let Some(forecast) = flow_forecast(review) else {
        return Vec::new();
    };
    edges_of(
        review,
        forecast
            .steps
            .iter()
            .filter_map(|entry| Some((entry.step.as_str(), entry.grant.as_ref()?))),
    )
}

/// Every dynamic edge of the step grants given, by step, that run on its own, in their order
/// and each scope's order of its `any_valid` members, then each input of a detached step bound
/// to anything decided at run time, in written order: its command's own approval covers the run
/// it hands off, and the person still sees what decides it.
fn edges_of<'g>(
    review: &ReviewModel,
    grants: impl IntoIterator<Item = (&'g str, &'g Map<String, Json>)>,
) -> Vec<Edge> {
    let Some(flow) = review.flow.as_ref() else {
        return Vec::new();
    };
    let graph = flow_review::graph_of(&flow.graph);
    let shape = Shape::new(graph);
    let edge = |step: &str, input: &str| {
        let binding = shape
            .member(step)
            .and_then(|member| member.get("inputs"))
            .and_then(|inputs| inputs.get(input))
            .and_then(Json::as_object);
        let over = binding
            .and_then(|binding| binding.get("each"))
            .and_then(Json::as_str)
            .and_then(|each| fan_out_of(&shape, each));
        Edge {
            text: edge_text(step, input, binding, over.map(|(_, over)| over)),
            agent: graph.is_some_and(|graph| {
                agent_fed(graph, step, input)
                    || over.is_some_and(|(holder, _)| fan_out_fed(graph, holder))
            }),
        }
    };
    let mut edges = Vec::new();
    for (step, grant) in grants {
        if policy_of(grant) != Some(RunPolicy::AllowScoped) {
            continue;
        }
        let names = grant
            .get("scope")
            .and_then(|scope| scope.get("any_valid"))
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str);
        for input in names {
            edges.push(edge(step, input));
        }
    }
    for step in graph
        .map(|graph| graph.steps.as_slice())
        .unwrap_or_default()
        .iter()
        .filter(|step| step.detached)
    {
        let inputs = shape
            .member(&step.step)
            .and_then(|member| member.get("inputs"))
            .and_then(Json::as_object);
        for (input, binding) in inputs.into_iter().flatten() {
            if binding.as_object().is_some_and(|form| {
                ["from", "each", "input", "service", "lease"]
                    .iter()
                    .any(|key| form.contains_key(*key))
            }) {
                edges.push(edge(&step.step, input));
            }
        }
    }
    edges
}

/// The step whose fan-out names its item `each`, with the list it reads.
fn fan_out_of<'g>(shape: &Shape<'g>, each: &str) -> Option<(&'g str, &'g Map<String, Json>)> {
    shape.graph?.steps.iter().find_map(|step| {
        let fan = shape.member(&step.step)?.get("for_each")?.as_object()?;
        (fan.get("as").and_then(Json::as_str) == Some(each))
            .then(|| fan.get("over").and_then(Json::as_object))
            .flatten()
            .map(|over| (step.step.as_str(), over))
    })
}

/// An edge in the decision pane's form, from the binding that decides it; an item of a fan-out
/// by the step and output its list comes from.
fn edge_text(
    step: &str,
    input: &str,
    binding: Option<&Map<String, Json>>,
    over: Option<&Map<String, Json>>,
) -> String {
    let text = |key: &str| {
        binding
            .and_then(|binding| binding.get(key))
            .and_then(Json::as_str)
    };
    if let Some(from) = text("from") {
        let what = binding.map(flow_review::output_of).unwrap_or_default();
        return strings::edge_from_step(step, input, from, what);
    }
    let by = if let Some(name) = text("input") {
        name.to_owned()
    } else if let Some(each) = text("each") {
        if let Some(over) = over
            && let Some(from) = over.get("from").and_then(Json::as_str)
        {
            return strings::edge_from_step(step, input, from, flow_review::output_of(over));
        }
        strings::decided_by_item(each)
    } else if let Some(service) = text("service") {
        strings::decided_by_ready(service)
    } else if let Some(lease) = text("lease") {
        strings::decided_by_lease(lease)
    } else {
        return format!("{step}.{input}");
    };
    strings::edge_from(step, input, &by)
}

/// Whether an agent feeds a step's input, as `command.graph` says.
fn agent_fed(graph: &CommandGraphResult, step: &str, input: &str) -> bool {
    let tail = format!("/inputs/{input}");
    graph.edges.iter().any(|edge| {
        edge.agent_fed && edge.to.as_deref() == Some(step) && edge.field.ends_with(&tail)
    })
}

/// Whether an agent feeds the list a step's fan-out reads, as `command.graph` says.
fn fan_out_fed(graph: &CommandGraphResult, step: &str) -> bool {
    graph.edges.iter().any(|edge| {
        edge.agent_fed && edge.to.as_deref() == Some(step) && edge.field.contains("/for_each")
    })
}

/// The children the forecast says the flow's tap approves with it, each a command that needs no
/// approval and has none in force that admits its file (`spec/policy/flows.md`, children
/// approved with the flow); none when no forecast was read.
pub(crate) fn approved_with_flow(review: &ReviewModel) -> &[ChildApprovalForecast] {
    flow_forecast(review).map_or(&[], |forecast| forecast.approve_children.as_slice())
}

/// Whether the flow's tap approves `command_id` with it: the forecast lists it, and neither its
/// saved examples nor those of anything below it failed, which the flow's decision never
/// overrides.
pub(crate) fn is_approved_with_flow(review: &ReviewModel, command_id: &str) -> bool {
    lists(review, command_id) && first_failing(review, command_id).is_none()
}

fn lists(review: &ReviewModel, command_id: &str) -> bool {
    approved_with_flow(review)
        .iter()
        .any(|child| child.command_id == command_id)
}

/// What is below a sub-flow, in written order; nothing for any other child.
fn below<'r>(review: &'r ReviewModel, command_id: &str) -> Vec<&'r str> {
    review
        .flow
        .as_ref()
        .map(|flow| flow.below(command_id))
        .unwrap_or_default()
}

/// The commands and flows inside the sub-flow `command_id` that the flow's tap approves with it,
/// at any depth, each once in written order; none for any other child.
pub(crate) fn approved_inside<'r>(review: &'r ReviewModel, command_id: &str) -> Vec<&'r str> {
    below(review, command_id)
        .into_iter()
        .filter(|id| is_approved_with_flow(review, id))
        .collect()
}

/// How many commands the flow's tap approves with it, once a sub-flow is one of them; none
/// otherwise, when the steps the page marks say it all.
pub(crate) fn commands_with_sub_flows(review: &ReviewModel) -> Option<usize> {
    let flow = review.flow.as_ref()?;
    let listed: Vec<&str> = approved_with_flow(review)
        .iter()
        .map(|child| child.command_id.as_str())
        .filter(|id| is_approved_with_flow(review, id))
        .collect();
    listed
        .iter()
        .any(|id| {
            flow.children
                .get(*id)
                .is_some_and(|facts| flow_review::is_flow(&facts.show))
        })
        .then_some(listed.len())
}

fn examples_failed(child: &ChildApprovalForecast) -> bool {
    child.examples == Some(ExamplesStatus::Failed)
}

/// `command_id`, or the first command below it, that the forecast lists with the flow but whose
/// saved examples failed on its file.
fn first_failing<'r>(review: &'r ReviewModel, command_id: &str) -> Option<&'r str> {
    let failing = |id: &str| {
        approved_with_flow(review)
            .iter()
            .find(|child| child.command_id == id && examples_failed(child))
            .map(|child| child.command_id.as_str())
    };
    failing(command_id).or_else(|| below(review, command_id).into_iter().find_map(failing))
}

/// The first command, in the written order of the steps and through each sub-flow, that the
/// forecast lists with the flow but whose saved examples failed on its file: the one the page
/// names as the reason the flow can't be approved, before the person presses Approve.
pub(crate) fn first_child_failing_examples(review: &ReviewModel) -> Option<String> {
    let graph = flow_review::graph_of(&review.flow.as_ref()?.graph)?;
    graph
        .steps
        .iter()
        .filter_map(|step| step.child.as_deref())
        .find_map(|id| first_failing(review, id))
        .map(str::to_owned)
}

/// The pin of a child whose approval in force admits its file, as `command.show` reports it.
fn approved_pin(flow: &flow_review::FlowReviewModel, command_id: &str) -> Option<ChildPin> {
    let facts = flow
        .children
        .get(command_id)
        .filter(|facts| facts.show.core.review_state == Some(ReviewState::Approved))?;
    Some(ChildPin {
        command_id: command_id.to_owned(),
        executable_digest: facts.show.core.executable_digest.clone()?,
        generation: facts.show.core.approval.as_ref()?.generation,
    })
}

/// The child of the first step, in written order, that is neither approved nor approved with
/// the flow, or, when it is a sub-flow that needs no approval of its own, the first command below
/// it that does: the one the page names as the reason the flow can't be approved yet.
pub(crate) fn first_unapproved_child(review: &ReviewModel) -> Option<String> {
    let flow = review.flow.as_ref()?;
    let graph = flow_review::graph_of(&flow.graph)?;
    let mut named: Vec<&str> = graph
        .steps
        .iter()
        .filter_map(|step| step.child.as_deref())
        .collect();
    named.extend(graph.children.iter().map(|child| child.command_id.as_str()));
    let blocking = named
        .into_iter()
        .find(|id| approved_pin(flow, id).is_none() && !is_approved_with_flow(review, id))?;
    let needs_its_own = |id: &str| {
        flow.children
            .get(id)
            .is_some_and(|facts| facts.show.core.needs_approval == Some(true))
    };
    let inside = (!needs_its_own(blocking))
        .then(|| {
            flow.below(blocking)
                .into_iter()
                .find(|id| needs_its_own(id) && approved_pin(flow, id).is_none())
        })
        .flatten();
    Some(inside.unwrap_or(blocking).to_owned())
}

/// What a flow's approval adds to the admission, or why it can't be sent yet: a child neither
/// approved nor approved with the flow, its examples failing, or a step with no grant. None for
/// any other command. Approving the flow accepts every dynamic edge the page lists: each is an
/// `any_valid` member of a grant the decision carries, so nothing more is chosen.
pub(crate) fn flow_decision(review: &ReviewModel) -> Result<Option<FlowDecision>, ActionError> {
    let Some(flow) = review.flow.as_ref() else {
        return Ok(None);
    };
    let graph = flow_review::graph_of(&flow.graph).ok_or(ActionError::FlowStepsUnread)?;
    // Without the forecast no child is known to be approved with the flow, so naming one as
    // not approved would blame the wrong fact.
    let forecast = flow_forecast(review).ok_or(ActionError::ForecastUnread)?;
    if let Some(failing) = first_child_failing_examples(review) {
        return Err(ActionError::ChildExamplesFailing(failing));
    }
    if let Some(blocking) = first_unapproved_child(review) {
        return Err(ActionError::ChildNotApproved(blocking));
    }
    let with_flow = approved_with_flow(review);
    let mut children = Vec::new();
    for child in &graph.children {
        let pin = approved_pin(flow, &child.command_id)
            .or_else(|| {
                with_flow
                    .iter()
                    .find(|listed| listed.command_id == child.command_id)
                    .map(|listed| ChildPin {
                        command_id: listed.command_id.clone(),
                        executable_digest: listed.executable_digest.clone(),
                        generation: listed.generation,
                    })
            })
            .ok_or_else(|| ActionError::ChildNotApproved(child.command_id.clone()))?;
        children.push(pin);
    }
    children.sort_by(|a, b| a.command_id.cmp(&b.command_id));
    let approve_children = with_flow
        .iter()
        .map(|listed| ChildApproval {
            command_id: listed.command_id.clone(),
            executable_digest: listed.executable_digest.clone(),
            schema_digest: listed.schema_digest.clone(),
        })
        .collect();
    let mut step_grants = Vec::new();
    for entry in &forecast.steps {
        let grant = entry
            .grant
            .clone()
            .ok_or_else(|| ActionError::StepGrantMissing(entry.step.clone()))?;
        step_grants.push(grant);
    }
    Ok(Some(FlowDecision {
        children,
        step_grants,
        approve_children,
    }))
}

/// The decision's own re-acknowledgments: the flows of the forecast's list it carries, in the
/// list's order, which is one the decision can name them in: each that could be
/// re-acknowledged and whose every listed flow it pins that could be is carried too.
pub(crate) fn own_reacknowledgments(review: &ReviewModel) -> Vec<Reacknowledgment> {
    let Some(result) = review.forecast.result() else {
        return Vec::new();
    };
    let mut carried = BTreeSet::new();
    let mut out = Vec::new();
    for entry in &result.reacknowledgments {
        let pins_hold = entry
            .pins_flows
            .iter()
            .all(|pinned| carried.contains(pinned));
        if entry.code.is_none() && pins_hold {
            carried.insert(entry.command_id.clone());
            out.push(Reacknowledgment {
                command_id: entry.command_id.clone(),
            });
        }
    }
    out
}

/// Whether the decision pane offers re-acknowledging at least one flow.
pub(crate) fn reacknowledge_offered(review: &ReviewModel) -> bool {
    review.show.core.review_state != Some(ReviewState::Approved)
        && review.forecast.result().is_some_and(|result| {
            result
                .reacknowledgments
                .iter()
                .any(|entry| entry.code.is_none())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each form of a binding a dynamic edge reads names what decides it, and an input no
    /// binding the graph lists decides reads as `step.input` alone.
    #[test]
    fn every_binding_form_names_what_decides_the_edge() {
        let binding = |value: Json| match value {
            Json::Object(map) => map,
            _ => Map::new(),
        };
        let cases = [
            (
                serde_json::json!({"from": "scan", "output": "/files"}),
                strings::edge_from_step("fix", "files", "scan", "/files"),
            ),
            (
                serde_json::json!({"from": "scan", "collect": "/files"}),
                strings::edge_from_step("fix", "files", "scan", "/files"),
            ),
            (
                serde_json::json!({"from": "scan", "deliverable": "report"}),
                strings::edge_from_step("fix", "files", "scan", "report"),
            ),
            (
                serde_json::json!({"input": "folder"}),
                strings::edge_from("fix", "files", "folder"),
            ),
            (
                serde_json::json!({"each": "issues"}),
                strings::edge_from("fix", "files", &strings::decided_by_item("issues")),
            ),
            (
                serde_json::json!({"service": "server", "ready": "/url"}),
                strings::edge_from("fix", "files", &strings::decided_by_ready("server")),
            ),
            (
                serde_json::json!({"lease": "port"}),
                strings::edge_from("fix", "files", &strings::decided_by_lease("port")),
            ),
        ];
        for (form, text) in cases {
            assert_eq!(
                edge_text("fix", "files", Some(&binding(form.clone())), None),
                text,
                "{form}"
            );
        }
        assert_eq!(edge_text("fix", "files", None, None), "fix.files");
        // A fan-out's item is named by the step and output its list comes from.
        let over = binding(serde_json::json!({"from": "triage", "output": "/issues"}));
        assert_eq!(
            edge_text(
                "fix",
                "issue",
                Some(&binding(serde_json::json!({"each": "issue", "path": ""}))),
                Some(&over)
            ),
            strings::edge_from_step("fix", "issue", "triage", "/issues")
        );
    }
}
