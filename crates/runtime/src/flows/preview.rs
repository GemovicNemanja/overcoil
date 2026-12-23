//! A flow's preview (`spec/protocol/operations.md`, `run.preview`): the flow's own invocation,
//! which runs no process, its gates forecast at its boundary, and each step, service and scope of
//! its own block with what its child would be given.
//!
//! **What is known before the run.** A step's input is bound now when a literal, a default its
//! child declares or one of the flow's own inputs gives it, and shown with its value, masked
//! when the child's declaration or the flow's own is sensitive. Every other input is decided at
//! run time, by an earlier step's output or deliverable, a fan-out's collection or item, a
//! service's readiness value or a lease, and shown with what decides it and the value schema
//! composition types it with. A sub-flow's own steps are never listed: its parent pins the
//! sub-flow, and the sub-flow's approval pins its steps.
//!
//! **The bound.** The `flow` member serialized is at most [`MAX_FLOW_BYTES`]; entries are added
//! in written order while the next one fits, and the rest are counted as left out.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde_json::{Map, Value as JsonValue, json};

use overcoil_catalogue::{Composition, Entry};
use overcoil_engine::bind::{self, BoundVersion2};
use overcoil_format::Document;
use overcoil_format::v2::{
    self, FlowService, FlowStep, Inputs, Source, SourceForm, StepBody, ValueSchema,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    BoundValue, CommandRunner, FlowPreview, GateResult, GateStatus, InvocationParams, Masked,
    PreviewAuthored, PreviewChild, PreviewChildKind, PreviewCommand, PreviewConfirmation,
    PreviewDetach, PreviewForEach, PreviewInput, PreviewSource, PreviewStep, Resolved,
    RunPreviewResult, StepKind,
};

use super::boundary::{self, FlowFacts};
use super::inputs;
use super::steps::declared;
use crate::error;
use crate::gates::{self, ForecastStatus};
use crate::ops::{Caller, internal, to_map};
use crate::server::Shared;

/// The most bytes a preview's `flow` member takes serialized.
pub const MAX_FLOW_BYTES: usize = 262_144;

/// `run.preview` of the flow `entry` holds, once its availability was checked: the expected
/// schema digest and the flow's inputs as `run.request` binds them, then its gates forecast and
/// its steps described. It starts nothing and records nothing.
pub(crate) async fn describe(
    shared: &Arc<Shared>,
    caller: &Caller,
    entry: &Entry,
    raw: &Map<String, JsonValue>,
    params: &InvocationParams,
) -> Result<Map<String, JsonValue>, Box<ProtocolError>> {
    let Some(declared_flow) = entry.version_2.as_deref() else {
        return Err(error::simple(
            "command_invalid",
            "The flow\u{2019}s file is invalid.",
        ));
    };
    let schema_digest = Document::V2(Box::new(declared_flow.clone())).schema_digest();
    if let Some(expected) = &params.expected_schema_digest
        && *expected != schema_digest
    {
        return Err(error::error(
            "stale_schema",
            "The command\u{2019}s parameter declarations changed.",
            Some("/params/expected_schema_digest"),
            json!({"current_schema_digest": schema_digest}),
        ));
    }
    let supplied: BTreeMap<String, JsonValue> = raw
        .get("inputs")
        .and_then(JsonValue::as_object)
        .map(|inputs| {
            inputs
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    let declarations = declared_flow.frontmatter.params.clone().unwrap_or_default();
    let bound = bind::bind_version_2(&declarations, &supplied).map_err(gates::bind_error)?;

    let (records, integrity, profiles, exported, keyed, declined) = shared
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
    let catalogue = shared.catalogue();
    let composition = Composition::from_catalogue(&catalogue);
    let commitment_key = shared.commitment_key();
    let forecast = boundary::forecast(&FlowFacts {
        entry,
        catalogue: &catalogue,
        composition: &composition,
        records: &records,
        integrity,
        profiles: &profiles,
        principal_id: &caller.principal.principal_id,
        schedule_id: None,
        inputs: &bound,
        commitment_key: &commitment_key,
        user: &shared.user,
        full_disk_access: shared.access.check(),
        captured_digest: None,
        step: None,
        unattended: false,
        basis: None,
        unapproved: crate::executor::unapproved(shared, &exported, &keyed, &declined),
    })?;
    let flow = &forecast.flow;
    let frontmatter = &flow.frontmatter;
    let timeout_seconds = frontmatter
        .timeout_seconds
        // A flow that parses declares its deadline (`spec/format/flows.md`).
        .ok_or_else(|| error::simple("command_invalid", "The flow declares no timeout."))?;
    let mut result = RunPreviewResult {
        simulated: false,
        command: PreviewCommand {
            id: frontmatter.id.clone(),
            root: entry.root.name.clone(),
            name: frontmatter.name.clone(),
            full_file_revision: forecast.full_file_revision.clone(),
            executable_digest: forecast.executable_digest.clone(),
            schema_digest: forecast.schema_digest.clone(),
        },
        authored: PreviewAuthored {
            title: frontmatter.title.clone(),
            risk: frontmatter.risk.into(),
            effects: None,
            outputs: None,
        },
        inputs: gates::masked_inputs(&inputs::as_bound(&bound)),
        resolved: Resolved {
            runner: CommandRunner::Flow,
            cwd: None,
            executable: None,
            argv: Vec::new(),
            environment: Vec::new(),
            profiles: Vec::new(),
            timeout_seconds: u64::from(timeout_seconds),
        },
        unresolved: Vec::new(),
        gates: forecast
            .gates
            .iter()
            .map(|gate| GateResult {
                gate: gate.gate.clone(),
                status: match gate.status {
                    ForecastStatus::Pass => GateStatus::Pass,
                    ForecastStatus::Fail => GateStatus::Fail,
                    ForecastStatus::Unknown => GateStatus::Unknown,
                },
                code: gate.code.clone(),
                details: gate.details.clone(),
            })
            .collect(),
        invocation_fingerprint: forecast.fingerprint.clone(),
        confirmation: None,
        flow: Some(bounded(steps(flow, &composition, &bound), MAX_FLOW_BYTES)),
    };
    result.confirmation = PreviewConfirmation::of(&result.gates);
    to_map(&result)
}

/// What one declared entry is in the block: a step or scope, or a service.
enum Written<'a> {
    Step(&'a FlowStep),
    Service(&'a FlowService),
}

/// Each step, service and scope of the flow's own block in `command.graph`'s order, with what its
/// child would be given.
pub(crate) fn steps(
    flow: &v2::Command,
    composition: &Composition,
    bound: &BoundVersion2,
) -> Vec<PreviewStep> {
    let v2::Run::Flow(block) = &flow.run else {
        return Vec::new();
    };
    let graph = &block.graph;
    let mut members: HashMap<&str, Written<'_>> = HashMap::new();
    for step in graph.all_steps() {
        members.insert(step.id.name.as_str(), Written::Step(step));
    }
    for service in graph.services() {
        members.insert(service.id.name.as_str(), Written::Service(service));
    }
    let schemas = composition.source_schemas(flow);
    let reading = Reading {
        bound,
        flow_params: flow.frontmatter.params.as_deref().unwrap_or_default(),
        schemas: &schemas,
    };
    declared(graph)
        .into_iter()
        .filter_map(|entry| {
            let member = members.get(entry.name.as_str())?;
            let (step, given) = match member {
                Written::Step(step) => (Some(*step), step.inputs.as_ref()),
                Written::Service(service) => (None, service.inputs.as_ref()),
            };
            let child = entry.child.as_ref().map(|command_id| PreviewChild {
                command_id: command_id.clone(),
                kind: match step.map(|step| &step.body) {
                    Some(StepBody::Flow(_)) => PreviewChildKind::Flow,
                    _ => PreviewChildKind::Command,
                },
                name: composition
                    .resolve(command_id)
                    .map(|member| member.name().to_owned()),
            });
            let params = entry
                .child
                .as_ref()
                .and_then(|command_id| composition.resolve(command_id))
                .map(overcoil_catalogue::Member::params);
            let inputs = match entry.kind {
                StepKind::Scope => BTreeMap::new(),
                StepKind::Call | StepKind::Service => reading.inputs(given, params.as_deref()),
            };
            Some(PreviewStep {
                step: entry.name,
                kind: entry.kind,
                scope: entry.scope,
                child,
                follows: entry.follows,
                conditional: step.is_some_and(|step| step.when.is_some()),
                always: entry.always,
                person: step.and_then(|step| step.person),
                for_each: step
                    .and_then(|step| step.for_each.as_ref())
                    .map(|fan| PreviewForEach {
                        over: reading.source(&fan.over, None),
                        max_items: u64::from(fan.max_items),
                        max_parallel: u64::from(fan.max_parallel),
                    }),
                poll: step.is_some_and(|step| step.poll.is_some()),
                retry: step.is_some_and(|step| step.retry.is_some()),
                detach: step
                    .and_then(|step| step.detach.as_ref())
                    .map(|detach| PreviewDetach {
                        max_live: u64::from(detach.max_live),
                        max_per_day: u64::from(detach.max_per_day),
                    }),
                offer_seconds: step
                    .and_then(FlowStep::offer_lifetime_seconds)
                    .map(u64::from),
                inputs,
            })
        })
        .collect()
}

/// What a step's sources are read against: the flow's own inputs as this preview bound them, the
/// flow's declarations, and the schema composition types each source with.
struct Reading<'a> {
    bound: &'a BoundVersion2,
    flow_params: &'a [v2::Parameter],
    schemas: &'a BTreeMap<String, Option<ValueSchema>>,
}

impl Reading<'_> {
    /// The inputs a step or service gives its child: every parameter a resolved child declares,
    /// each by its binding or, left unbound, by its default; for a child that resolves to
    /// nothing, only what the step binds. A parameter neither bound nor defaulted has no value
    /// to show and is left out.
    fn inputs(
        &self,
        given: Option<&Inputs>,
        params: Option<&[v2::Parameter]>,
    ) -> BTreeMap<String, PreviewInput> {
        let bindings: Vec<_> = given
            .map(|inputs| inputs.bindings.iter().collect())
            .unwrap_or_default();
        let binding = |name: &str| {
            bindings
                .iter()
                .find(|binding| binding.parameter.name == name)
                .map(|binding| &binding.source)
        };
        let Some(params) = params else {
            return bindings
                .iter()
                .map(|binding| {
                    (
                        binding.parameter.name.clone(),
                        self.source(&binding.source, None),
                    )
                })
                .collect();
        };
        params
            .iter()
            .filter_map(|param| {
                let name = param.name();
                let sensitive = bind::is_sensitive_version_2(param).then_some(name);
                let shown = match binding(name) {
                    Some(source) => self.source(source, sensitive),
                    None => now(&bind::default_of_version_2(param)?, sensitive),
                };
                Some((name.to_owned(), shown))
            })
            .collect()
    }

    /// One source as the preview shows it: a literal or one of the flow's own inputs now, masked
    /// for `masked`, the parameter it binds when that is sensitive, or when the flow's own input
    /// is; anything else at run time.
    fn source(&self, source: &Source, masked: Option<&str>) -> PreviewInput {
        let later = |from: PreviewSource| PreviewInput::RunTime {
            from,
            schema: self
                .schemas
                .get(&source.field)
                .cloned()
                .flatten()
                .and_then(|schema| serde_json::to_value(schema).ok())
                .and_then(|schema| match schema {
                    JsonValue::Object(schema) => Some(schema),
                    _ => None,
                })
                .unwrap_or_default(),
        };
        match &source.form {
            SourceForm::Literal(value) => now(value, masked),
            SourceForm::Input(name) => {
                let input = self.bound.get(&name.name);
                let flow_sensitive = self
                    .flow_params
                    .iter()
                    .find(|param| param.name() == name.name)
                    .is_some_and(bind::is_sensitive_version_2);
                let masked = masked.or(flow_sensitive.then_some(name.name.as_str()));
                // A file that parses declares every input it reads, and binding binds every
                // declared one, so the value is there; a mask stands in for one that isn't.
                match input {
                    Some(input) => now(&input.value, masked),
                    None => now(&JsonValue::Null, Some(name.name.as_str())),
                }
            }
            SourceForm::Output { .. } => later(PreviewSource::Output),
            SourceForm::Collect { .. } => later(PreviewSource::Collect),
            SourceForm::Deliverable { .. } => later(PreviewSource::Deliverable),
            SourceForm::Each { .. } => later(PreviewSource::Each),
            SourceForm::Ready { .. } => later(PreviewSource::Ready),
            SourceForm::Lease(_) => later(PreviewSource::Lease),
        }
    }
}

/// A value known now, or the mask naming the parameter `masked` when it is sensitive.
fn now(value: &JsonValue, masked: Option<&str>) -> PreviewInput {
    PreviewInput::Now {
        value: match masked {
            Some(param) => BoundValue::Masked(Masked {
                masked: true,
                param: Some(param.to_owned()),
            }),
            None => match value {
                JsonValue::String(text) => BoundValue::Text(text.clone()),
                JsonValue::Bool(flag) => BoundValue::Boolean(*flag),
                JsonValue::Number(number) => match number.as_i64() {
                    Some(integer) => BoundValue::Integer(integer),
                    None => BoundValue::Json(value.clone()),
                },
                other => BoundValue::Json(other.clone()),
            },
        },
    }
}

/// The steps, in order, while the `flow` member they make serialized stays within `limit`
/// bytes; the first that doesn't fit and every one after it are counted as left out.
pub(crate) fn bounded(steps: Vec<PreviewStep>, limit: usize) -> FlowPreview {
    let total = steps.len();
    let size =
        |value: &FlowPreview| serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len());
    let mut kept = Vec::with_capacity(total);
    let mut steps_bytes = 0usize;
    for step in steps {
        let step_bytes = serde_json::to_vec(&step).map_or(usize::MAX, |bytes| bytes.len());
        let count = kept.len() + 1;
        let empty = FlowPreview {
            steps: Vec::new(),
            truncated: count < total,
            omitted: u64::try_from(total - count).unwrap_or(u64::MAX),
        };
        // The empty list's brackets, each step, and a comma between two.
        let fits = size(&empty)
            .saturating_add(steps_bytes)
            .saturating_add(step_bytes)
            .saturating_add(count - 1)
            <= limit;
        if !fits {
            break;
        }
        steps_bytes = steps_bytes.saturating_add(step_bytes);
        kept.push(step);
    }
    let omitted = total - kept.len();
    FlowPreview {
        steps: kept,
        truncated: omitted > 0,
        omitted: u64::try_from(omitted).unwrap_or(u64::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(name: &str, padding: usize) -> PreviewStep {
        PreviewStep {
            step: name.to_owned(),
            kind: StepKind::Call,
            scope: None,
            child: None,
            follows: Vec::new(),
            conditional: false,
            always: false,
            person: None,
            for_each: None,
            poll: false,
            retry: false,
            detach: None,
            offer_seconds: None,
            inputs: [(
                "word".to_owned(),
                PreviewInput::Now {
                    value: BoundValue::Text("x".repeat(padding)),
                },
            )]
            .into_iter()
            .collect(),
        }
    }

    /// Entries are kept in written order while the next one fits; the first that doesn't stops
    /// the list, even when a later one would fit, and the rest are counted as left out. A list
    /// that fits whole is not cut, and the bound holds at its exact edge.
    #[test]
    fn a_flows_steps_stop_at_the_first_that_does_not_fit() {
        let steps = vec![step("a", 100), step("b", 1_000), step("c", 1)];
        let whole = bounded(steps.clone(), usize::MAX);
        assert_eq!(whole.steps.len(), 3);
        assert!(!whole.truncated);
        assert_eq!(whole.omitted, 0);
        let exact = serde_json::to_vec(&whole).unwrap().len();
        assert_eq!(bounded(steps.clone(), exact), whole);

        let cut = bounded(steps.clone(), 600);
        assert_eq!(
            cut.steps
                .iter()
                .map(|s| s.step.as_str())
                .collect::<Vec<_>>(),
            ["a"]
        );
        assert!(cut.truncated);
        assert_eq!(cut.omitted, 2);
        assert!(serde_json::to_vec(&cut).unwrap().len() <= 600);

        let one_short = bounded(steps, exact - 1);
        assert_eq!(one_short.steps.len(), 2);
        assert_eq!(one_short.omitted, 1);
        assert!(serde_json::to_vec(&one_short).unwrap().len() < exact);
    }

    /// A value known now is shown as its type, a `json` one as itself, and a sensitive one as a
    /// mask naming its parameter, never its value.
    #[test]
    fn a_value_known_now_is_masked_when_sensitive() {
        let shown = |value: JsonValue, masked: Option<&str>| {
            serde_json::to_value(now(&value, masked)).unwrap()
        };
        assert_eq!(
            shown(json!("Downloads"), None),
            json!({"bound": "now", "value": "Downloads"})
        );
        assert_eq!(shown(json!(30), None), json!({"bound": "now", "value": 30}));
        assert_eq!(
            shown(json!(["log", "tmp"]), None),
            json!({"bound": "now", "value": ["log", "tmp"]})
        );
        assert_eq!(
            shown(json!("s3cret"), Some("token")),
            json!({"bound": "now", "value": {"masked": true, "param": "token"}})
        );
    }
}
