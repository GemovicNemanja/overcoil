//! A valid flow block as a graph of steps with spans: `spec/format/flows.md` and
//! `spec/format/flow.schema.json`.
//!
//! The graph holds what the block says and where it says it. Every name, binding, condition and
//! child reference keeps its byte span into the file and its `field`, `/run` and a JSON Pointer
//! into the block's value, so a check that reads other files, such as composition in the
//! `catalogue` crate, can report a diagnostic in the flow file the way the format does. Members
//! the block leaves out keep the schema's defaults here; the canonical form takes the block as
//! written instead.

use serde_json::Value as JsonValue;

use crate::diagnostic::ByteSpan;
use crate::string_enum;

/// A flow block with no error.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowGraph {
    /// The top-level steps, in written order.
    pub steps: Vec<FlowStep>,
    /// The flow's own outputs, in written order.
    pub outputs: Vec<FlowOutput>,
    /// The steps `result` names, in written order: the first that ran gives the flow's task
    /// status and links, and every one that ran adds its summary. Empty when the block has no
    /// `result`.
    pub result: Vec<FlowName>,
    /// The steps whose deliverables outlive the flow.
    pub keep: Vec<FlowName>,
    /// The block's value, its content lines' YAML.
    pub span: ByteSpan,
}

/// A name the block declares or refers to: a step, service, fan-out item, lease, flow
/// parameter or child parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowName {
    pub name: String,
    /// The name's node, or the key that writes it for a lease or a binding.
    pub span: ByteSpan,
    /// `/run` and a JSON Pointer to the name in the block's value.
    pub field: String,
}

/// A step: a call step that runs one child, or a scope that holds inner steps.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowStep {
    pub id: FlowName,
    /// The step's mapping.
    pub span: ByteSpan,
    /// `/run` and a JSON Pointer to the step's mapping.
    pub field: String,
    pub body: StepBody,
    /// The child's parameter bindings; `None` when the step has no `inputs`.
    pub inputs: Option<Inputs>,
    /// The steps of the same list this step follows; `None` when the step doesn't say, so it
    /// follows the step written before it.
    pub needs: Option<Vec<FlowName>>,
    pub when: Option<Condition>,
    pub on_failure: OnFailure,
    /// Whether this is a clean-up step.
    pub always: bool,
    pub for_each: Option<ForEach>,
    pub poll: Option<Poll>,
    pub retry: Option<Retry>,
    pub person: Option<Person>,
    pub wait_seconds: Option<u32>,
    /// How long an offer the step makes stays open, as the file writes it; `None` when it leaves
    /// it out, so its offers last [`DEFAULT_OFFER_SECONDS`].
    pub offer_seconds: Option<u32>,
    pub detach: Option<Detach>,
}

/// How long an offer stays open when its step leaves `offer_seconds` out: 24 hours
/// (`spec/format/flow.schema.json`).
pub const DEFAULT_OFFER_SECONDS: u32 = 86_400;

/// The longest `offer_seconds` a step may name: 7 days (`spec/format/flow.schema.json`).
pub const MAX_OFFER_SECONDS: u32 = 604_800;

impl FlowStep {
    /// How long an offer this step makes stays open, in seconds: its `offer_seconds`, or
    /// [`DEFAULT_OFFER_SECONDS`]; `None` for a step that makes no offer, one with neither
    /// `person: offer` nor `detach` (`spec/format/flows.md`, people and hand-offs).
    pub fn offer_lifetime_seconds(&self) -> Option<u32> {
        (self.person == Some(Person::Offer) || self.detach.is_some())
            .then(|| self.offer_seconds.unwrap_or(DEFAULT_OFFER_SECONDS))
    }
}

/// What a step runs.
#[derive(Debug, Clone, PartialEq)]
pub enum StepBody {
    /// A work command, by `command`.
    Command(ChildRef),
    /// A sub-flow, by `flow`.
    Flow(ChildRef),
    /// Inner steps, with the services and leases around them.
    Scope(FlowScope),
}

/// A child named by its immutable ID, with the `name` hint the file writes beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildRef {
    pub id: String,
    pub id_span: ByteSpan,
    /// The display hint. It is outside the executable digest and never names the child.
    pub name: Option<FlowName>,
    /// The child mapping.
    pub span: ByteSpan,
    /// `/run` and a JSON Pointer to the child mapping.
    pub field: String,
    /// The `command` or `flow` key that holds the mapping.
    pub key_span: ByteSpan,
}

/// A scope's members.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowScope {
    /// Started in written order before the inner steps.
    pub services: Vec<FlowService>,
    pub leases: Vec<Lease>,
    pub steps: Vec<FlowStep>,
}

/// A service a scope starts.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowService {
    pub id: FlowName,
    pub command: ChildRef,
    pub inputs: Option<Inputs>,
    /// The service's mapping.
    pub span: ByteSpan,
    pub field: String,
}

/// A lease: an integer from `low` to `high`, inclusive, for each live item of the scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    /// The lease's name, spanning its key.
    pub name: FlowName,
    pub low: u16,
    pub high: u16,
}

/// A step's or service's `inputs`.
#[derive(Debug, Clone, PartialEq)]
pub struct Inputs {
    /// The `inputs` key.
    pub key_span: ByteSpan,
    pub field: String,
    /// One binding per child parameter, in written order.
    pub bindings: Vec<Binding>,
}

/// One child parameter and where its value comes from.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    /// The child parameter's name, spanning its key.
    pub parameter: FlowName,
    pub source: Source,
}

/// Where a value comes from: a binding, `over`, `dedupe_key` or a flow output.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub form: SourceForm,
    /// The value: the literal as written, or the mapping that names the source.
    pub span: ByteSpan,
    pub field: String,
}

/// The forms of `spec/format/flows.md`, bindings. Pointers are RFC 6901 JSON Pointers, and the
/// empty pointer is the whole value.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceForm {
    /// A value written as itself, or under `literal`.
    Literal(JsonValue),
    /// The flow's own parameter.
    Input(FlowName),
    /// The value at `pointer` in a step's outputs.
    Output { from: FlowName, pointer: String },
    /// The values at `pointer` in the outputs of every item of a fan-out.
    Collect { from: FlowName, pointer: String },
    /// The resolved path of the first deliverable with `label` in a step's result.
    Deliverable { from: FlowName, label: String },
    /// The value at `pointer` in the current item of a fan-out.
    Each { item: FlowName, pointer: String },
    /// The value at `pointer` in a scope service's readiness value.
    Ready { service: FlowName, pointer: String },
    /// The integer the current scope item leased.
    Lease(FlowName),
}

/// A condition in `when`.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub form: ConditionForm,
    /// The condition's mapping.
    pub span: ByteSpan,
    pub field: String,
}

/// The forms of `spec/format/flows.md`, conditions.
#[derive(Debug, Clone, PartialEq)]
pub enum ConditionForm {
    /// The step's run ended in one of the run states, as the `protocol` area names them.
    Process {
        step: FlowName,
        states: Vec<String>,
    },
    /// The step's result reports one of the statuses, as the `results` area names them.
    Task {
        step: FlowName,
        statuses: Vec<String>,
    },
    /// The assertion holds over the step's outputs.
    Assert {
        step: FlowName,
        assertion: Assertion,
    },
    /// The assertion holds over the flow's own parameter, the value `{input}` binds.
    Input {
        input: FlowName,
        assertion: Assertion,
    },
    All(Vec<Condition>),
    Any(Vec<Condition>),
    Not(Box<Condition>),
}

/// A saved-example assertion over a step's outputs or a flow parameter
/// (`spec/results/examples.md`, assertions).
#[derive(Debug, Clone, PartialEq)]
pub struct Assertion {
    /// `exists`, `equals`, `not_equals`, `contains`, `count` or `matches`.
    pub check: String,
    pub path: String,
    pub value: Option<JsonValue>,
    pub min: Option<u64>,
    pub max: Option<u64>,
    pub pattern: Option<String>,
    /// The assertion's mapping.
    pub span: ByteSpan,
    pub field: String,
}

/// A step's fan-out.
#[derive(Debug, Clone, PartialEq)]
pub struct ForEach {
    pub over: Source,
    /// The item's name, for `each` bindings.
    pub item: FlowName,
    pub max_items: u32,
    /// The `max_items` value.
    pub max_items_span: ByteSpan,
    pub max_parallel: u32,
}

/// A poll: the child runs again every `every_seconds` until `until` holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Poll {
    /// The `poll` key.
    pub key_span: ByteSpan,
    pub every_seconds: u32,
    pub max_seconds: u32,
    pub until: Assertion,
}

/// A retry after an attempt ends in one of `states`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retry {
    /// The `retry` key.
    pub key_span: ByteSpan,
    pub attempts: u32,
    /// `failed` or `timed_out`.
    pub states: Vec<String>,
    pub delay_seconds: u32,
}

/// A detached hand-off.
#[derive(Debug, Clone, PartialEq)]
pub struct Detach {
    pub dedupe_key: Source,
    pub max_live: u32,
    pub max_per_day: u32,
}

/// One of the flow's own outputs.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowOutput {
    /// The output's name, spanning its key.
    pub name: FlowName,
    /// `{from, output}` or `{from, collect}`.
    pub source: Source,
}

string_enum! {
    /// What a failed step does to its list.
    pub enum OnFailure {
        Stop = "stop",
        Continue = "continue",
    }
}

string_enum! {
    /// What happens when a person must be in front of a step's child; the `policy` area
    /// defines each.
    pub enum Person {
        Wait = "wait",
        Offer = "offer",
        Skip = "skip",
    }
}

impl FlowGraph {
    /// Every step in written order: each top-level step, and a scope's inner steps right after
    /// the scope.
    pub fn all_steps(&self) -> Vec<&FlowStep> {
        let mut all = Vec::new();
        for step in &self.steps {
            all.push(step);
            if let StepBody::Scope(scope) = &step.body {
                all.extend(scope.steps.iter());
            }
        }
        all
    }

    /// Every service in written order.
    pub fn services(&self) -> Vec<&FlowService> {
        self.steps
            .iter()
            .filter_map(|step| match &step.body {
                StepBody::Scope(scope) => Some(scope.services.iter()),
                _ => None,
            })
            .flatten()
            .collect()
    }
}
